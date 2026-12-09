//! Theme tokens: the named colours, lengths and durations that every series and plugin draws
//! with, so one theme restyles all of them (DESIGN §4.3, ADR 0039).
//!
//! Draw commands name tokens through [`Paint::Token`] and [`Length::Token`], and the host
//! resolves them with [`Theme::paint`] and [`Theme::pixels`] when it draws. Code that lays
//! things out reads lengths and durations from a [`Theme`] directly.
//!
//! A [`Theme`] is one of the built-in [`Palette`]s with [`Overrides`] on top, and gives every
//! token a value. A theme file holds the palette and the overrides (see [`Theme::parse`]); the
//! host applies further overrides for one chart or panel with [`Theme::with`].

use alloc::collections::BTreeMap;
use core::fmt;

use crate::{Color, Length, Paint};

mod file;
mod palettes;
mod tokens;

pub use file::{FileError, Problem};
pub use tokens::{ColorToken, LengthToken, MotionToken};

/// A theme: a palette and the token values that replace the palette's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Theme {
    /// The palette that gives every token its value unless `overrides` has one.
    pub palette: Palette,
    /// The token values that replace the palette's.
    pub overrides: Overrides,
}

impl Theme {
    /// The theme of `palette` with no overrides.
    #[must_use]
    pub fn new(palette: Palette) -> Self {
        Self {
            palette,
            overrides: Overrides::default(),
        }
    }

    /// The colour of `token`.
    #[must_use]
    pub fn color(&self, token: ColorToken) -> Color {
        self.overrides
            .colors
            .get(&token)
            .copied()
            .unwrap_or_else(|| self.palette.color(token))
    }

    /// The length of `token`, in pixels.
    #[must_use]
    pub fn length(&self, token: LengthToken) -> f32 {
        self.overrides
            .lengths
            .get(&token)
            .copied()
            .unwrap_or_else(|| token.default_pixels())
    }

    /// The duration of `token`, in milliseconds.
    #[must_use]
    pub fn motion(&self, token: MotionToken) -> u32 {
        self.overrides
            .motions
            .get(&token)
            .copied()
            .unwrap_or_else(|| token.default_millis())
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

    /// This theme with `overrides` on top, such as the ones a host keeps for one chart or panel.
    /// A token both set keeps the value from `overrides`.
    #[must_use]
    pub fn with(&self, overrides: &Overrides) -> Self {
        let mut theme = self.clone();
        theme.overrides.apply(overrides);
        theme
    }
}

/// A built-in set of token values, which a [`Theme`] starts from.
///
/// Each one meets the WCAG AA contrast ratios that [`ColorToken`] describes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Palette {
    /// Dark text on white.
    Light,
    /// Light text on a dark blue-grey.
    #[default]
    Dark,
    /// Dark text on white, with blue and vermilion for up and down, which people with red-green
    /// colour blindness can tell apart.
    ColorBlind,
}

impl Palette {
    /// Every palette.
    pub const ALL: [Self; 3] = [Self::Light, Self::Dark, Self::ColorBlind];

    /// The palette's name in theme files, such as `dark`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::ColorBlind => "color-blind",
        }
    }

    /// The palette called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|palette| palette.name() == name)
    }

    /// The palette's colour for `token`.
    #[must_use]
    pub const fn color(self, token: ColorToken) -> Color {
        match self {
            Self::Light => palettes::light(token),
            Self::Dark => palettes::dark(token),
            Self::ColorBlind => palettes::color_blind(token),
        }
    }
}

impl fmt::Display for Palette {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Token values that replace a palette's, or those of another set of overrides.
///
/// Lengths aren't checked here, as with [`Length::Pixels`]; [`Overrides::parse`] refuses
/// negative and non-finite ones in files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overrides {
    /// Colours by token.
    pub colors: BTreeMap<ColorToken, Color>,
    /// Lengths in pixels by token.
    pub lengths: BTreeMap<LengthToken, f32>,
    /// Durations in milliseconds by token.
    pub motions: BTreeMap<MotionToken, u32>,
}

impl Overrides {
    /// Whether these overrides set no token.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.colors.is_empty() && self.lengths.is_empty() && self.motions.is_empty()
    }

    /// Sets every token `other` sets, replacing the value here.
    pub fn apply(&mut self, other: &Self) {
        self.colors.extend(&other.colors);
        self.lengths.extend(&other.lengths);
        self.motions.extend(&other.motions);
    }
}

#[cfg(test)]
mod tests;
