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

use alloc::borrow::ToOwned;
use alloc::collections::BTreeMap;
#[cfg(not(target_has_atomic = "ptr"))]
use alloc::rc::Rc as Shared;
use alloc::string::String;
#[cfg(target_has_atomic = "ptr")]
use alloc::sync::Arc as Shared;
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
mod token_map;
mod tokens;
mod value;

pub(crate) use contrast::contrast;
pub use dashes::DashToken;
pub use file::{About, FileError, Modes, Problem, ThemeFile};
pub use fonts::{FontToken, GenericFamily, WeightToken};
pub use lengths::Lengths;
pub use tokens::{ColorToken, Kind, Knob, LengthToken, MotionToken, Token};
pub use value::{Value, ValueError};

pub(crate) use value::parse_color;

use token_map::TokenMap;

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
    table: TokenMap<Resolved>,
    /// Where each value in `table` came from.
    origins: TokenMap<Origin>,
    /// Each surface-relative token's values on steps 1 to 4 of the ladder.
    /// `table` holds its value on step 0.
    raised: TokenMap<Vec<Resolved>>,
    /// What resolving `layers` found wrong.
    warnings: Vec<Warning>,
}

impl Theme {
    /// The step of the ladder of surfaces a chart on the background is drawn on.
    pub const BACKGROUND_STEP: u8 = 0;

    /// The highest step of the ladder of surfaces a draw list can be drawn on: a panel on a panel
    /// on a panel. `color.surface-4` lies one step above it, for what `{surface+1}` raises there.
    pub const TOP_STEP: u8 = 3;

    /// The ladder's last step, which lies under a control on a selected row or a track of
    /// [`Theme::TOP_STEP`].
    const LAST_STEP: u8 = Self::TOP_STEP + 1;

    /// The step to draw a floating panel on, such as a dialog, given its step in dark mode.
    ///
    /// Dark mode returns `dark_step`, since panels get lighter as they rise. Light mode always
    /// returns 2, the surface of raised panels. Steps 3 and 4 are for what stands out on one
    /// (ADR 0103). Pass the result to [`raise`](crate::raise()) or [`Theme::resolve_tokens`].
    #[must_use]
    pub const fn raised_step(&self, dark_step: u8) -> u8 {
        match self.mode {
            Mode::Light => 2,
            Mode::Dark => dark_step,
        }
    }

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
            table: TokenMap::new(),
            origins: TokenMap::new(),
            raised: TokenMap::new(),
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

    /// Who made the theme: the [`About`] of the topmost layer that gives one, or `None` if no
    /// layer does. An overlay file that gives one hides the theme's under it, so a picker that
    /// lists theme files reads each file's [`Layer::about`].
    #[must_use]
    pub fn about(&self) -> Option<&About> {
        self.layers
            .iter()
            .rev()
            .map(|layer| &layer.about)
            .find(|about| !about.is_empty())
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

    /// Removes the top layer and resolves the remaining layers again.
    /// Returns `None` if only the base remains and there is no layer to remove.
    pub fn pop(&mut self) -> Option<Layer> {
        let layer = self.layers.pop()?;
        self.resolve();
        Some(layer)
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
            .get(token)
            .cloned()
            .unwrap_or(Resolved::Number(0.0))
    }

    /// The colour of `token`.
    #[must_use]
    pub fn color(&self, token: ColorToken) -> Color {
        if let Some(Resolved::Color(color)) = self.table.get(token.into()) {
            *color
        } else {
            TRANSPARENT
        }
    }

    /// The length of `token`, in pixels.
    #[must_use]
    pub fn length(&self, token: LengthToken) -> f32 {
        if let Some(Resolved::Length(pixels)) = self.table.get(token.into()) {
            *pixels
        } else {
            0.0
        }
    }

    /// The duration of `token`, in milliseconds.
    #[must_use]
    pub fn motion(&self, token: MotionToken) -> u32 {
        if let Some(Resolved::Duration(millis)) = self.table.get(token.into()) {
            *millis
        } else {
            0
        }
    }

    /// The families to draw `font` in, in order of preference. The last is a
    /// [`GenericFamily`]'s name. A resolved font keeps its own families under any theme.
    #[must_use]
    pub fn families<'a>(&'a self, font: &'a Font) -> &'a [String] {
        match font {
            Font::Resolved(font) => &font.families,
            Font::Token(token) => self
                .font_families(*token)
                .map_or(&[], |families| families.as_slice()),
        }
    }

    /// Fixes a token's families for drawing or measuring under another theme.
    #[must_use]
    pub fn font(&self, token: FontToken) -> Font {
        Font::Resolved(ResolvedFont {
            token,
            families: self.font_families(token).cloned().unwrap_or_default(),
        })
    }

    fn font_families(&self, token: FontToken) -> Option<&Families> {
        if let Some(Resolved::Font(families)) = self.table.get(token.into()) {
            Some(families)
        } else {
            None
        }
    }

    /// The weight to draw `weight` at, from 100 to 900 in steps of 100.
    #[must_use]
    pub fn weight(&self, weight: Weight) -> u16 {
        match weight {
            Weight::Number(number) => Weight::resolved(f32::from(number)),
            Weight::Token(token) => {
                if let Some(Resolved::Weight(weight)) = self.table.get(token.into()) {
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
                if let Some(Resolved::Dash(pattern)) = self.table.get(token.into()) {
                    *pattern
                } else {
                    DashPattern::SOLID
                }
            }
        }
    }

    /// The colour to draw `paint` in, on step `step` of the ladder of surfaces: 0 for a chart on
    /// the background, 1 for one on a panel, and so on up to [`Theme::TOP_STEP`]; a higher step
    /// draws as [`Theme::TOP_STEP`]. A colour written in terms of `{surface}` follows the step;
    /// any other is the same on every step. [`Paint::Raised`] reaches step 4, one above the top.
    #[must_use]
    pub fn paint(&self, paint: Paint, step: u8) -> Color {
        let step = step.min(Self::TOP_STEP);
        match paint {
            Paint::Color(color) => color,
            Paint::Token(token) => self.color_on(token, step),
            Paint::Raised(token, raise) => self.color_on(token, step.saturating_add(raise)),
            Paint::Surface(raise) => {
                let step = step.saturating_add(raise).min(Self::TOP_STEP);
                self.color(ColorToken::surface(step))
            }
        }
    }

    /// The colour of `token` on step `step` of the ladder, at most step 4.
    fn color_on(&self, token: ColorToken, step: u8) -> Color {
        let raised = usize::from(step.min(Self::LAST_STEP))
            .checked_sub(1)
            .and_then(|index| self.raised.get(token.into())?.get(index));
        match raised {
            Some(Resolved::Color(color)) => *color,
            Some(
                Resolved::Length(_)
                | Resolved::Duration(_)
                | Resolved::Number(_)
                | Resolved::Font(_)
                | Resolved::Weight(_)
                | Resolved::Dash(_),
            ) => TRANSPARENT,
            None => self.color(token),
        }
    }

    /// The paint for text on `fill`, with a contrast of at least 4.5 to 1 (WCAG 1.4.3). Both are
    /// on step `step` of the ladder.
    ///
    /// It is `color.text` or `color.background`, whichever contrasts more, so the text stays in
    /// the theme and Inspect can name its token. A see-through one is skipped. If neither is
    /// left with 4.5, it is black or white, since one of those reaches 4.5 on any fill. A
    /// see-through fill counts as lying over the surface of `step`.
    #[must_use]
    pub fn ink_on(&self, fill: Paint, step: u8) -> Paint {
        let surface = self.paint(Paint::Surface(0), step);
        contrast::ink(self.paint(fill, step), surface, |token| {
            self.color_on(token, step)
        })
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
        let origin = self.origins.get(token).copied().unwrap_or(Origin::Base);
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
    /// layer's file set that isn't a token or is a token's old name, every value a layer
    /// skipped, unused plugin tokens, every text or mark colour below the WCAG AA contrast
    /// that the base meets, and every step of the ladder of surfaces too close to the one under
    /// it. The engine never refuses a theme for these; the host decides whether to show them.
    #[must_use]
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// The warnings about what the layers' sources held: names that aren't tokens, old names,
    /// and values that didn't read.
    fn layer_warnings(&self) -> Vec<Warning> {
        let mut warnings = Vec::new();
        for (layer, entry) in self.layers.iter().enumerate() {
            let start = warnings.len();
            // Keys sort by name first, so a token set in several sections warns once.
            let mut names = entry
                .plugin_values
                .iter()
                .map(|((name, _), _)| name)
                .peekable();
            while let Some(name) = names.next() {
                if names.peek() == Some(&name) {
                    continue;
                }
                warnings.push(Warning::Unused {
                    layer,
                    name: name.clone(),
                });
                if warnings.len() - start == ThemeFile::MAX_NOTED {
                    break;
                }
            }
            for name in &entry.skipped {
                warnings.push(Warning::Skipped {
                    layer,
                    name: name.clone(),
                });
            }
        }
        for (layer, entry) in self.layers.iter().enumerate() {
            for old in &entry.renamed {
                if let Some(new) = Token::from_old_name(old) {
                    warnings.push(Warning::Renamed {
                        layer,
                        old: old.clone(),
                        new,
                    });
                }
            }
        }
        for (layer, entry) in self.layers.iter().enumerate() {
            for (token, value) in &entry.bad_values {
                warnings.push(Warning::BadValue {
                    layer,
                    token: *token,
                    value: value.clone(),
                });
            }
        }
        warnings
    }

    /// Resolves the layers until the marks of live and paper trading stand apart from every
    /// other colour. While they don't, the topmost layer that sets either loses its values for
    /// both, with a warning for each such layer.
    fn resolve(&mut self) {
        let mut dropped = Vec::new();
        let mut mark_warnings = Vec::new();
        let resolved = loop {
            let resolution = resolve::resolve(&self.layers, self.mode, dropped.clone());
            // `color_on` reads the table, so the check needs this round's values.
            self.table = resolution.table;
            self.raised = resolution.raised;
            self.origins = resolution.origins;
            if contrast::marks_apart(|token, step| self.color_on(token, step)) {
                break resolution.warnings;
            }
            let topmost_setter = [ColorToken::Live, ColorToken::Paper]
                .into_iter()
                .filter_map(|token| match self.origins.get(token.into()) {
                    Some(Origin::Layer { index, .. }) => Some(*index),
                    Some(Origin::Base) | None => None,
                })
                .max();
            mark_warnings.push(Warning::MarksTooClose {
                layer: topmost_setter,
            });
            let Some(index) = topmost_setter else {
                break resolution.warnings;
            };
            for token in [ColorToken::Live, ColorToken::Paper] {
                for mode in [None, Some(self.mode)] {
                    dropped.push((Origin::Layer { index, mode }, token.into()));
                }
            }
        };
        let mut warnings = self.layer_warnings();
        warnings.extend(resolved);
        warnings.extend(mark_warnings);
        warnings.extend(contrast::ladder(&self.table));
        warnings.extend(contrast::check(self.raised_step(1), |token, step| {
            self.color_on(token, step)
        }));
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
    /// Overrides by full plugin token name and section (`None` for both modes).
    /// Kept for saving, outside the engine token tables used by the resolver.
    pub plugin_values: PluginValues,
    /// The names the layer's file set that aren't tokens, such as a typo or a token from a newer
    /// engine. [`Theme::warnings`] lists them.
    pub skipped: Vec<String>,
    /// The tokens the layer's source set to text that isn't a value, with the text. A theme
    /// file refuses such a value; a host reading a layer kept as strings, such as a chart's in
    /// `workspace.json`, skips it and lists it here, and [`Theme::warnings`] lists them.
    pub bad_values: Vec<(Token, String)>,
    /// The old names of tokens the layer's file used, in its keys or its values, which it read
    /// as the tokens' new names. [`Theme::warnings`] lists them.
    pub renamed: Vec<String>,
    /// Whether the layer may set the host-only tokens, `color.live` and `color.paper`. The host
    /// trusts the built-in layers and the user's changes, and not a layer from a file, such as a
    /// workspace's or a gallery theme. A new layer isn't trusted.
    pub trusted: bool,
    /// Who made the layer, from its file's `about.` names.
    pub about: About,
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

    /// The layer a host puts on top of all the others while the user asks for reduced motion,
    /// called `Reduced motion`: every duration 0, whatever the layers below set (ADR 0060).
    #[must_use]
    pub fn reduced_motion() -> Self {
        let mut layer = Self::new("Reduced motion");
        let zero = Value::zero();
        for token in MotionToken::ALL {
            layer.set(token, zero.clone());
        }
        layer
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

    /// The token called `name`, or the one whose old name it is, which the layer then notes in
    /// [`Layer::renamed`] for its warning. `None` if no token has the name.
    pub fn read_name(&mut self, name: &str) -> Option<Token> {
        Token::from_name(name).or_else(|| {
            let token = Token::from_old_name(name)?;
            note_once(&mut self.renamed, name);
            Some(token)
        })
    }

    /// Notes in [`Layer::renamed`] each old name of a token that `value` refers to.
    pub fn note_old_references(&mut self, value: &Value) {
        for name in value.names() {
            if Token::from_old_name(name).is_some() {
                note_once(&mut self.renamed, name);
            }
        }
    }

    /// Notes in [`Layer::skipped`] that the layer's file set `name`, which isn't a token.
    pub fn skip(&mut self, name: &str) {
        note_once(&mut self.skipped, name);
    }

    /// Whether the layer sets no token.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
            && self.light.is_empty()
            && self.dark.is_empty()
            && self.plugin_values.0.is_empty()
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

/// A layer's plugin overrides, sorted by full name and then by section.
/// A sorted list avoids a second copy of the B-tree code in the lite web build (#527).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginValues(Vec<((String, Option<Mode>), Value)>);

impl PluginValues {
    /// The overrides in name order. A section of `None` sets both modes.
    pub fn iter(&self) -> impl Iterator<Item = &((String, Option<Mode>), Value)> {
        self.0.iter()
    }

    /// Sets an override and returns the previous value for that name and section.
    pub fn insert(&mut self, key: (String, Option<Mode>), value: Value) -> Option<Value> {
        match self.0.binary_search_by(|(entry, _)| entry.cmp(&key)) {
            Ok(index) => self
                .0
                .get_mut(index)
                .map(|(_, old)| core::mem::replace(old, value)),
            Err(index) => {
                self.0.insert(index, (key, value));
                None
            }
        }
    }

    /// Keeps the overrides for which `keep` returns true.
    pub fn retain(&mut self, mut keep: impl FnMut(&str, Option<Mode>) -> bool) {
        self.0.retain(|((name, mode), _)| keep(name, *mode));
    }
}

impl From<BTreeMap<(String, Option<Mode>), Value>> for PluginValues {
    fn from(values: BTreeMap<(String, Option<Mode>), Value>) -> Self {
        Self(values.into_iter().collect())
    }
}

/// Whether a full plugin token name has two ids as ADR 0060 requires.
#[must_use]
pub fn is_plugin_token(name: &str) -> bool {
    let Some((plugin, token)) = name
        .strip_prefix("plugin/")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    // Match achart_abi::manifest::valid_id without making drawing depend on the ABI.
    [plugin, token].into_iter().all(|id| {
        (1..=64).contains(&id.len())
            && id
                .bytes()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_'))
    })
}

/// Adds `name` to `names`, unless it's there already or `names` holds [`ThemeFile::MAX_NOTED`]
/// names.
fn note_once(names: &mut Vec<String>, name: &str) {
    if names.len() < ThemeFile::MAX_NOTED && !names.iter().any(|seen| seen == name) {
        names.push(name.to_owned());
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

// Keep the vector from theme resolution. Sharing a slice instead costs another
// word per font and pushes the lite Wasm build over its size budget (#383).
type Families = Shared<Vec<String>>;

/// A font token and its validated families, shared by all text resolved with this theme.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ResolvedFont {
    token: FontToken,
    families: Families,
}

impl ResolvedFont {
    pub(crate) const fn token(&self) -> FontToken {
        self.token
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
    /// Sharing the original vector keeps a single pointer in each text command.
    Font(Families),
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
    /// No loaded plugin declares this token. The layer keeps its values for the next save.
    Unused {
        /// The layer's index in the stack.
        layer: usize,
        /// The full name, such as `plugin/achart.rsi/overbought`.
        name: String,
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
    /// A layer's file named a token by its old name, which it still reads for two releases.
    Renamed {
        /// The layer's place in [`Theme::layers`].
        layer: usize,
        /// The old name.
        old: String,
        /// The token it names now.
        new: Token,
    },
    /// A step of the ladder of surfaces lies less than 0.01 from the step below it in OKLab, so a
    /// panel on it barely shows.
    FlatLadder {
        /// The step, from 1 to 4.
        step: u8,
    },
    /// `color.live` or `color.paper` lies too close to the other or to another colour: less than
    /// 0.1 apart in OKLab, or for `color.live` less than 30 degrees of hue from a colourful one.
    MarksTooClose {
        /// The layer whose values for both were dropped, so the marks took the values below it,
        /// or `None` if the base's values are too close to a layer's colours and stay.
        layer: Option<usize>,
    },
    /// A colour has less contrast with the one behind it than WCAG AA asks for.
    LowContrast {
        /// The colour in front, such as text.
        front: ColorToken,
        /// The colour behind it.
        back: ColorToken,
        /// The step of the ladder both are drawn on, which a surface-relative colour depends on.
        step: u8,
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
    /// It lies on a chain by which a step of the ladder of surfaces reads `{surface}`, and was
    /// the one taken out to break it.
    SurfaceInLadder,
    /// It refers to `color.live` or `color.paper`; only the other mark may refer to one.
    HostOnly(String),
    /// It sets a host-only token from a layer that isn't trusted, such as a workspace's.
    Untrusted,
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
            Self::HostOnly(name) => write!(f, "only the host may use `{name}`"),
            Self::Untrusted => f.write_str("only a trusted layer may set it"),
            Self::SurfaceInLadder => {
                f.write_str("a surface would depend on `{surface}`, which it is part of")
            }
        }
    }
}

#[cfg(test)]
mod tests;
