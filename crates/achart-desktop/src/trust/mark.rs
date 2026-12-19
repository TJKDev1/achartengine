//! The user's trust mark: a symbol and colour drawn on every host trust screen so a plugin
//! can't forge one (ADR 0064).

use core::fmt;

use achart_draw::theme::{ColorToken, Theme};
use achart_draw::{Color, Oklch};

/// The WCAG AA contrast ratio normal text needs against its background (WCAG 1.4.3).
const MIN_TEXT_CONTRAST: f64 = 4.5;

/// Rounding headroom above 1.0 for OKLCH lightness: `Color::rgb(255, 255, 255).to_oklch()`
/// lands within `1e-15` of 1.0, so round-tripping white stays valid.
const LIGHTNESS_EPSILON: f64 = 1e-12;

/// The symbol and colour the user picks at setup to recognise host-drawn trust screens
/// (ADR 0064).
///
/// The desktop host keeps the mark out of every plugin-facing API and message, and draws it at
/// the start of every trust screen's heading so a screen forged inside a plugin panel lacks it.
///
/// The checks in [`new`](Self::new) and [`from_oklch`](Self::from_oklch) hold for the mark's
/// whole life: the symbol is 1 to [`MAX_SYMBOL_BYTES`](Self::MAX_SYMBOL_BYTES) bytes with at least
/// one visible character and no control, bidirectional, invisible format, or whitespace
/// characters, and the colour is opaque.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TrustMark {
    /// 1 to [`MAX_SYMBOL_BYTES`](Self::MAX_SYMBOL_BYTES) bytes, with at least one visible
    /// character and free of control, bidirectional, invisible format, and whitespace characters.
    symbol: String,
    /// Opaque sRGB colour (`a == 255`).
    color: Color,
}

impl TrustMark {
    /// The longest symbol a trust mark may hold, in UTF-8 bytes.
    ///
    /// Fits any single Unicode symbol, including variation selectors or short sequences, and a
    /// brief monogram, while keeping the badge compact on narrow trust screens.
    pub const MAX_SYMBOL_BYTES: usize = 16;

    /// Creates a trust mark with `symbol` and an opaque sRGB `color`.
    ///
    /// # Errors
    ///
    /// Checks run in this order, and the first failure is returned:
    ///
    /// 1. [`TrustMarkError::SymbolTooLong`] if `symbol` is longer than
    ///    [`MAX_SYMBOL_BYTES`](Self::MAX_SYMBOL_BYTES) bytes,
    /// 2. [`TrustMarkError::ControlCharacter`] if `symbol` contains a control character, a
    ///    bidirectional control (`U+061C`, `U+200E..=U+200F`, `U+202A..=U+202E`, `U+2066..=U+2069`),
    ///    or an invisible format character (`U+00AD`, `U+200B`, `U+2060..=U+2065`, `U+FEFF`),
    /// 3. [`TrustMarkError::Whitespace`] if `symbol` contains whitespace,
    /// 4. [`TrustMarkError::EmptySymbol`] if `symbol` is empty or consists only of joiners or
    ///    variation selectors (`U+200C..=U+200D`, `U+FE00..=U+FE0F`),
    /// 5. [`TrustMarkError::NotOpaque`] if `color.a < 255`.
    pub fn new(symbol: impl Into<String>, color: Color) -> Result<Self, TrustMarkError> {
        let symbol = symbol.into();
        check_symbol(&symbol)?;
        if color.a != u8::MAX {
            return Err(TrustMarkError::NotOpaque);
        }
        Ok(Self { symbol, color })
    }

    /// Creates a trust mark with `symbol` and an opaque OKLCH `color`.
    ///
    /// Positive chroma outside sRGB is brought into gamut by [`Color::from_oklch`] while keeping
    /// its lightness and hue (ADR 0060).
    ///
    /// # Errors
    ///
    /// The symbol errors of [`new`](Self::new), then [`TrustMarkError::InvalidOklch`] if any
    /// component isn't finite, `lightness` or `alpha` lies outside `0..=1`, or `chroma` is
    /// negative, and [`TrustMarkError::NotOpaque`] if `alpha < 1`.
    pub fn from_oklch(symbol: impl Into<String>, color: Oklch) -> Result<Self, TrustMarkError> {
        let symbol = symbol.into();
        check_symbol(&symbol)?;
        check_oklch(color)?;
        Ok(Self {
            symbol,
            color: Color::from_oklch(color),
        })
    }

    /// The mark's symbol.
    #[must_use]
    pub fn symbol(&self) -> &str {
        &self.symbol
    }

    /// The mark's opaque sRGB colour.
    #[must_use]
    pub const fn color(&self) -> Color {
        self.color
    }

    /// The mark's colour in OKLCH (ADR 0060).
    #[must_use]
    pub fn oklch(&self) -> Oklch {
        let oklch = self.color.to_oklch();
        Oklch {
            lightness: oklch.lightness.clamp(0.0, 1.0),
            ..oklch
        }
    }

    /// An opaque ink colour for drawing [`symbol`](Self::symbol) over [`color`](Self::color)
    /// that reaches at least 4.5:1 WCAG AA contrast.
    ///
    /// Prefers `theme`'s `color.text` or `color.background` when opaque and contrasting enough,
    /// and falls back to black or white otherwise.
    #[must_use]
    pub fn ink(&self, theme: &Theme) -> Color {
        badge_ink(self.color, theme)
    }
}

/// Why [`TrustMark::new`] or [`TrustMark::from_oklch`] rejected a symbol or colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustMarkError {
    /// The symbol is empty or contains only invisible joiners or variation selectors.
    EmptySymbol,
    /// The symbol is longer than [`TrustMark::MAX_SYMBOL_BYTES`] bytes.
    SymbolTooLong {
        /// Number of bytes given.
        len: usize,
        /// The most bytes allowed.
        max: usize,
    },
    /// The symbol contains a control, bidirectional, or invisible format character, such as a line
    /// break, NUL, bidi override, or zero-width space.
    ControlCharacter,
    /// The symbol contains whitespace.
    Whitespace,
    /// The colour isn't opaque.
    NotOpaque,
    /// An OKLCH colour has a non-finite part, a lightness or opacity outside `0..=1`, or a
    /// negative chroma.
    InvalidOklch,
}

impl fmt::Display for TrustMarkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySymbol => {
                f.write_str("a trust mark symbol needs at least one visible character")
            }
            Self::SymbolTooLong { len, max } => {
                write!(
                    f,
                    "trust mark symbol is {len} bytes, more than the {max}-byte limit"
                )
            }
            Self::ControlCharacter => f.write_str(
                "a trust mark symbol can't contain control, bidirectional, or invisible format \
                 characters",
            ),
            Self::Whitespace => f.write_str("a trust mark symbol can't contain whitespace"),
            Self::NotOpaque => f.write_str("a trust mark colour must be opaque"),
            Self::InvalidOklch => f.write_str(
                "an OKLCH trust mark colour needs finite components, lightness and alpha in 0..=1, \
                 and non-negative chroma",
            ),
        }
    }
}

impl std::error::Error for TrustMarkError {}

fn check_symbol(symbol: &str) -> Result<(), TrustMarkError> {
    if symbol.len() > TrustMark::MAX_SYMBOL_BYTES {
        return Err(TrustMarkError::SymbolTooLong {
            len: symbol.len(),
            max: TrustMark::MAX_SYMBOL_BYTES,
        });
    }
    if symbol.chars().any(is_disallowed_control) {
        return Err(TrustMarkError::ControlCharacter);
    }
    if symbol.chars().any(char::is_whitespace) {
        return Err(TrustMarkError::Whitespace);
    }
    if symbol.chars().all(is_joiner_or_variation_selector) {
        return Err(TrustMarkError::EmptySymbol);
    }
    Ok(())
}

/// Control characters, bidi controls, and invisible format characters that could reorder or hide
/// text on a trust screen.
pub(super) fn is_disallowed_control(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{200B}'
                | '\u{200E}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// Joiners and variation selectors allowed inside an emoji sequence, but invisible on their own.
fn is_joiner_or_variation_selector(c: char) -> bool {
    matches!(c, '\u{200C}'..='\u{200D}' | '\u{FE00}'..='\u{FE0F}')
}

fn check_oklch(color: Oklch) -> Result<(), TrustMarkError> {
    let Oklch {
        lightness,
        chroma,
        hue,
        alpha,
    } = color;
    let finite =
        lightness.is_finite() && chroma.is_finite() && hue.is_finite() && alpha.is_finite();
    if !finite
        || !(0.0..=1.0 + LIGHTNESS_EPSILON).contains(&lightness)
        || chroma < 0.0
        || !(0.0..=1.0).contains(&alpha)
    {
        return Err(TrustMarkError::InvalidOklch);
    }
    if alpha < 1.0 {
        return Err(TrustMarkError::NotOpaque);
    }
    Ok(())
}

/// Picks an opaque ink colour for `fill` reaching at least [`MIN_TEXT_CONTRAST`] (4.5:1).
///
/// Every opaque sRGB colour has at least `sqrt(21) ≈ 4.58:1` against either black or white, so
/// the fallback always meets WCAG AA even when the theme's text and background don't.
fn badge_ink(fill: Color, theme: &Theme) -> Color {
    let themed = [
        theme.color(ColorToken::Text),
        theme.color(ColorToken::Background),
    ];
    let best_themed = themed
        .into_iter()
        .filter(|color| color.a == u8::MAX)
        .map(|color| (color, contrast_ratio(color, fill)))
        .max_by(|(_, a), (_, b)| a.total_cmp(b));
    if let Some((color, ratio)) = best_themed
        && ratio >= MIN_TEXT_CONTRAST
    {
        return color;
    }
    let black = Color::rgb(0, 0, 0);
    let white = Color::rgb(255, 255, 255);
    if contrast_ratio(black, fill) >= contrast_ratio(white, fill) {
        black
    } else {
        white
    }
}

/// WCAG 2 contrast ratio between two opaque colours, from 1 to 21.
pub(crate) fn contrast_ratio(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// WCAG 2 relative luminance of an opaque sRGB colour, from 0 (black) to 1 (white).
fn luminance(color: Color) -> f64 {
    0.2126 * linear_channel(color.r)
        + 0.7152 * linear_channel(color.g)
        + 0.0722 * linear_channel(color.b)
}

/// Linear sRGB light of one byte channel, recovered from OKLab's cube-root lightness on grey so
/// this crate stays free of `powf` and keeps `achart-draw`'s exact transfer curve.
fn linear_channel(byte: u8) -> f64 {
    let lightness = Color::rgb(byte, byte, byte).to_oklab().lightness;
    (lightness * lightness * lightness).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests;
