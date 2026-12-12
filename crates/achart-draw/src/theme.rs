//! Theme tokens: the named colours, lengths, durations, fonts, weights and dashes that every
//! series and plugin draws with, so one theme restyles all of them (DESIGN §4.3, ADR 0039,
//! ADR 0060, ADR 0061).
//!
//! Draw commands name tokens through [`Paint`], [`Length`], [`Font`], [`Weight`] and [`Dash`],
//! and the host resolves them with [`Theme::paint`], [`Theme::pixels`], [`Theme::families`],
//! [`Theme::weight`] and [`Theme::dash`] when it draws. Code that lays things out reads lengths
//! and durations from a [`Theme`] directly.
//!
//! A theme is the engine's base, a stack of [`Layer`]s and a [`Mode`]. A layer sets some tokens
//! to [`Value`]s, which may refer to other tokens and to knobs such as `knob.roundness`, so a
//! knob moves every token the base writes in terms of it.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use crate::{Color, Dash, DashPattern, Font, Length, Paint, Weight};

mod base;
mod commands;
mod contrast;
mod dashes;
mod file;
mod fonts;
mod lengths;
mod resolve;
mod tokens;
mod value;

pub use dashes::DashToken;
pub use file::{FileError, Modes, Problem, ThemeFile};
pub use fonts::{FontToken, GenericFamily, WeightToken};
pub use lengths::Lengths;
pub use tokens::{ColorToken, Kind, Knob, LengthToken, MotionToken, Token};
pub use value::{Value, ValueError};

/// A theme: the engine's base, layers on top of it, and the mode to draw in.
///
/// For each token, the topmost layer that sets it wins, and within a layer a value for the
/// current mode beats one for both. The base gives every token a value at the bottom. The theme
/// resolves the stack whenever a layer or the mode changes, so reading a token looks it up in a
/// table.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    layers: Vec<Layer>,
    mode: Mode,
    /// Every token's value, resolved from `layers` in `mode`.
    table: BTreeMap<Token, Resolved>,
    /// Where each value in `table` came from.
    origins: BTreeMap<Token, Origin>,
    /// What resolving `layers` found wrong.
    warnings: Vec<Warning>,
}

impl Theme {
    /// The base alone, in `mode`.
    #[must_use]
    pub fn new(mode: Mode) -> Self {
        Self::from_layers(mode, Vec::new())
    }

    /// The base with `layers` on it, the last on top, in `mode`.
    #[must_use]
    pub fn from_layers(mode: Mode, layers: Vec<Layer>) -> Self {
        let mut theme = Self {
            layers,
            mode,
            table: BTreeMap::new(),
            origins: BTreeMap::new(),
            warnings: Vec::new(),
        };
        theme.resolve();
        theme
    }

    /// The layers on the base, the last on top.
    #[must_use]
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// The mode the theme draws in.
    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Switches the theme to `mode`.
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.resolve();
    }

    /// Puts `layer` on top.
    pub fn push(&mut self, layer: Layer) {
        self.layers.push(layer);
        self.resolve();
    }

    /// This theme with `layer` on top, such as the values a host keeps for one chart or panel.
    #[must_use]
    pub fn with(&self, layer: Layer) -> Self {
        let mut layers = self.layers.clone();
        layers.push(layer);
        Self::from_layers(self.mode, layers)
    }

    /// The value of `token`.
    #[must_use]
    pub fn resolved(&self, token: Token) -> Resolved {
        self.table
            .get(&token)
            .cloned()
            .unwrap_or(Resolved::Number(0.0))
    }

    /// The colour of `token`.
    #[must_use]
    pub fn color(&self, token: ColorToken) -> Color {
        if let Some(Resolved::Color(color)) = self.table.get(&token.into()) {
            *color
        } else {
            TRANSPARENT
        }
    }

    /// The length of `token`, in pixels.
    #[must_use]
    pub fn length(&self, token: LengthToken) -> f32 {
        if let Some(Resolved::Length(pixels)) = self.table.get(&token.into()) {
            *pixels
        } else {
            0.0
        }
    }

    /// The duration of `token`, in milliseconds.
    #[must_use]
    pub fn motion(&self, token: MotionToken) -> u32 {
        if let Some(Resolved::Duration(millis)) = self.table.get(&token.into()) {
            *millis
        } else {
            0
        }
    }

    /// The families to draw `font` in, in order of preference. The last is a
    /// [`GenericFamily`]'s name.
    #[must_use]
    pub fn families(&self, font: Font) -> &[String] {
        let Font::Token(token) = font;
        if let Some(Resolved::Font(families)) = self.table.get(&token.into()) {
            families
        } else {
            &[]
        }
    }

    /// The weight to draw `weight` at, from 100 to 900 in steps of 100.
    #[must_use]
    pub fn weight(&self, weight: Weight) -> u16 {
        match weight {
            Weight::Number(number) => Weight::resolved(f32::from(number)),
            Weight::Token(token) => {
                if let Some(Resolved::Weight(weight)) = self.table.get(&token.into()) {
                    *weight
                } else {
                    REGULAR
                }
            }
        }
    }

    /// The pattern to draw `dash` with.
    #[must_use]
    pub fn dash(&self, dash: Dash) -> DashPattern {
        match dash {
            Dash::Pattern(pattern) => pattern,
            Dash::Token(token) => {
                if let Some(Resolved::Dash(pattern)) = self.table.get(&token.into()) {
                    *pattern
                } else {
                    DashPattern::SOLID
                }
            }
        }
    }

    /// The colour to draw `paint` in.
    #[must_use]
    pub fn paint(&self, paint: Paint) -> Color {
        match paint {
            Paint::Color(color) => color,
            Paint::Token(token) => self.color(token),
        }
    }

    /// The pixels of `length`.
    #[must_use]
    pub fn pixels(&self, length: Length) -> f32 {
        match length {
            Length::Pixels(pixels) => pixels,
            Length::Token(token) => self.length(token),
        }
    }

    /// Where the value of `token` comes from, and the value as written, such as
    /// `mix({knob.canvas}, {knob.ink}, 0.06 * {knob.contrast})`. An inspector shows this, and
    /// resetting a token in a layer means removing it from that layer.
    #[must_use]
    pub fn source(&self, token: Token) -> Source {
        let origin = self.origins.get(&token).copied().unwrap_or(Origin::Base);
        let value = match origin {
            Origin::Layer { index, mode } => self.layers.get(index).and_then(|layer| match mode {
                Some(mode) => layer.for_mode(mode).get(&token),
                None => layer.values.get(&token),
            }),
            Origin::Base => None,
        };
        let value = value
            .cloned()
            .or_else(|| Value::parse_for(token.kind(), base::text(token, self.mode)).ok())
            .unwrap_or_else(Value::zero);
        Source { origin, value }
    }

    /// What the theme drops or warns about: every value the resolver dropped, every name a
    /// layer's file set that isn't a token, every value a layer skipped, and every text or mark
    /// colour below the WCAG AA contrast that the base meets. The engine never refuses a theme for
    /// these; the host decides whether to show them.
    #[must_use]
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    fn resolve(&mut self) {
        let resolution = resolve::resolve(&self.layers, self.mode);
        let skipped = self.layers.iter().enumerate().flat_map(|(index, layer)| {
            layer.skipped.iter().map(move |name| Warning::Skipped {
                layer: index,
                name: name.clone(),
            })
        });
        let bad_values = self.layers.iter().enumerate().flat_map(|(index, layer)| {
            layer
                .bad_values
                .iter()
                .map(move |(token, value)| Warning::BadValue {
                    layer: index,
                    token: *token,
                    value: value.clone(),
                })
        });
        let mut warnings: Vec<Warning> = skipped.chain(bad_values).collect();
        warnings.extend(resolution.warnings);
        warnings.extend(contrast::check(&resolution.table));
        self.table = resolution.table;
        self.origins = resolution.origins;
        self.warnings = warnings;
    }
}

/// The base alone in dark mode.
impl Default for Theme {
    fn default() -> Self {
        Self::new(Mode::default())
    }
}

/// The colour a token of another kind reads as, which resolving never gives.
const TRANSPARENT: Color = Color {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};

/// The weight a weight token of another kind reads as, which resolving never gives.
const REGULAR: u16 = 400;

/// Light or dark: which of its colours a theme draws with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mode {
    /// Dark text on a light background.
    Light,
    /// Light text on a dark background.
    #[default]
    Dark,
}

impl Mode {
    /// Both modes.
    pub const ALL: [Self; 2] = [Self::Light, Self::Dark];

    /// The mode's name in theme files, `light` or `dark`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Values a theme puts on the base, such as a theme file, the user's changes or one chart's.
///
/// The host names a layer and decides the order; the engine doesn't know what a layer stands for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layer {
    /// The name the host gives it, such as "Stone", "Your changes" or "Chart 2".
    pub name: String,
    /// Values for both modes.
    pub values: BTreeMap<Token, Value>,
    /// Values for light mode, which beat the same token's value in `values`.
    pub light: BTreeMap<Token, Value>,
    /// Values for dark mode, which beat the same token's value in `values`.
    pub dark: BTreeMap<Token, Value>,
    /// The names the layer's file set that aren't tokens, such as a typo or a token from a newer
    /// engine. [`Theme::warnings`] lists them.
    pub skipped: Vec<String>,
    /// The tokens the layer's source set to text that isn't a value, with the text. A theme
    /// file refuses such a value; a host reading a layer kept as strings, such as a chart's in
    /// `workspace.json`, skips it and lists it here, and [`Theme::warnings`] lists them.
    pub bad_values: Vec<(Token, String)>,
}

impl Layer {
    /// A layer called `name` that sets nothing.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// The engine's `color-blind` layer, which sets the colours of data, drawings and the accent
    /// in each mode to ones people with the common kinds of colour blindness tell apart.
    #[must_use]
    pub fn color_blind() -> Self {
        base::color_blind()
    }

    /// Sets `token` to `value` in both modes.
    pub fn set(&mut self, token: impl Into<Token>, value: impl Into<Value>) {
        self.values.insert(token.into(), value.into());
    }

    /// Sets `token` to `value` in `mode`.
    pub fn set_for(&mut self, mode: Mode, token: impl Into<Token>, value: impl Into<Value>) {
        let values = match mode {
            Mode::Light => &mut self.light,
            Mode::Dark => &mut self.dark,
        };
        values.insert(token.into(), value.into());
    }

    /// Whether the layer sets no token.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty() && self.light.is_empty() && self.dark.is_empty()
    }

    /// The values for `mode` alone.
    #[must_use]
    pub const fn for_mode(&self, mode: Mode) -> &BTreeMap<Token, Value> {
        match mode {
            Mode::Light => &self.light,
            Mode::Dark => &self.dark,
        }
    }
}

/// A theme the engine builds in, by its name in theme files and settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuiltIn {
    /// The base, in the mode the user picks.
    Default,
    /// The base in light mode.
    Light,
    /// The base in dark mode.
    Dark,
    /// The base with the [`color-blind`](Layer::color_blind) layer, in light mode.
    ColorBlind,
}

impl BuiltIn {
    /// Every built-in theme.
    pub const ALL: [Self; 4] = [Self::Default, Self::Light, Self::Dark, Self::ColorBlind];

    /// The theme's name, such as `color-blind`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::ColorBlind => "color-blind",
        }
    }

    /// The built-in theme called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|theme| theme.name() == name)
    }

    /// The only mode the theme has, or `None` if it has both.
    #[must_use]
    pub const fn only_mode(self) -> Option<Mode> {
        match self {
            Self::Default => None,
            Self::Light | Self::ColorBlind => Some(Mode::Light),
            Self::Dark => Some(Mode::Dark),
        }
    }

    /// The layers the theme puts on the base.
    #[must_use]
    pub fn layers(self) -> Vec<Layer> {
        match self {
            Self::Default | Self::Light | Self::Dark => Vec::new(),
            Self::ColorBlind => alloc::vec![Layer::color_blind()],
        }
    }

    /// The theme, in `mode` if it has both.
    #[must_use]
    pub fn theme(self, mode: Mode) -> Theme {
        Theme::from_layers(self.only_mode().unwrap_or(mode), self.layers())
    }
}

impl fmt::Display for BuiltIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A token's resolved value, rounded for drawing.
#[derive(Clone, Debug, PartialEq)]
pub enum Resolved {
    /// A colour.
    Color(Color),
    /// A length in pixels, at least 0.
    Length(f32),
    /// A duration in whole milliseconds.
    Duration(u32),
    /// A number, such as a knob's.
    Number(f64),
    /// A font's families, in order of preference, ending in a [`GenericFamily`]'s name.
    Font(Vec<String>),
    /// A text weight, from 100 to 900 in steps of 100.
    Weight(u16),
    /// A dash pattern.
    Dash(DashPattern),
}

/// Where a token's value comes from: the base, or a layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    /// The engine's base.
    Base,
    /// A layer of the theme.
    Layer {
        /// The layer's place in [`Theme::layers`], 0 at the bottom.
        index: usize,
        /// The mode the value is for, or `None` for both.
        mode: Option<Mode>,
    },
}

/// The value that sets a token, and where it comes from ([`Theme::source`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// The layer, or the base.
    pub origin: Origin,
    /// The value as written.
    pub value: Value,
}

/// Something wrong with a theme that it draws around ([`Theme::warnings`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Warning {
    /// A layer's value didn't resolve, so the token took its next value down: the same layer's
    /// value for both modes if this one was for one mode, then the layers below.
    Dropped {
        /// The layer's place in [`Theme::layers`].
        layer: usize,
        /// The mode the value was for, or `None` for both.
        mode: Option<Mode>,
        /// The token it was for.
        token: Token,
        /// Why it was dropped.
        reason: Reason,
    },
    /// A base value didn't resolve because of a value a layer set, such as
    /// `2 * {knob.weight}` with the knob at `1e300`, a line too wide to draw. The token took the
    /// value the base gives without any layers.
    BaseFailed {
        /// The token whose base value failed.
        token: Token,
        /// The layer's place in [`Theme::layers`].
        layer: usize,
        /// The mode the layer's value was for, or `None` for both.
        mode: Option<Mode>,
        /// The token the layer set, such as the knob.
        set: Token,
        /// Why the base value failed.
        reason: Reason,
    },
    /// A layer's file set a name that isn't a token, which the layer skipped.
    Skipped {
        /// The layer's place in [`Theme::layers`].
        layer: usize,
        /// The name.
        name: String,
    },
    /// A layer's source set a token to text that isn't a value, which the layer skipped
    /// ([`Layer::bad_values`]).
    BadValue {
        /// The layer's place in [`Theme::layers`].
        layer: usize,
        /// The token.
        token: Token,
        /// The text.
        value: String,
    },
    /// A colour has less contrast with the one behind it than WCAG AA asks for.
    LowContrast {
        /// The colour in front, such as text.
        front: ColorToken,
        /// The colour behind it.
        back: ColorToken,
        /// The contrast ratio, from 1 to 21.
        ratio: f64,
        /// The least ratio WCAG AA asks for: 4.5 for text and 3 for marks.
        minimum: f64,
    },
}

/// Why the resolver dropped a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// It names a token that doesn't exist, or uses `below` on one at the bottom.
    UnknownToken(String),
    /// Its result, or a part of it, has the wrong kind, such as a colour for a length.
    WrongKind,
    /// Its result isn't finite, such as a product too large for `f64`, or a length too large
    /// for the `f32` it's drawn in.
    NotFinite,
    /// It calls a function that doesn't exist, or with the wrong number of values.
    BadCall(String),
    /// It lies on a cycle of references, and was the one taken out to break it.
    Cycle,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownToken(name) => write!(f, "no token is called `{name}`"),
            Self::WrongKind => f.write_str("the kinds don't fit"),
            Self::NotFinite => f.write_str("the result isn't a finite number"),
            Self::BadCall(function) => {
                write!(
                    f,
                    "`{function}` isn't a function, or has the wrong number of values"
                )
            }
            Self::Cycle => f.write_str("it refers back to itself"),
        }
    }
}

#[cfg(test)]
mod tests;
