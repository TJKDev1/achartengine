//! The user's trust mark: a symbol and colour drawn on every host trust screen so a plugin
//! can't forge one (ADR 0064).

use core::fmt;

use achart_abi::manifest::valid_name;
use achart_draw::theme::Theme;
use achart_draw::{Color, Oklch};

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
/// whole life: the symbol is 1 to [`MAX_SYMBOL_BYTES`](Self::MAX_SYMBOL_BYTES) bytes without
/// whitespace that would be a [`valid_name`] for a plugin, so every character in it can be seen,
/// and the colour is opaque.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TrustMark {
    /// 1 to [`MAX_SYMBOL_BYTES`](Self::MAX_SYMBOL_BYTES) bytes without whitespace, and a
    /// [`valid_name`].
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
    /// 2. [`TrustMarkError::ControlCharacter`] if `symbol` contains a control or another character
    ///    that can't be seen, which a plugin's name can't hold either (ADR 0012),
    /// 3. [`TrustMarkError::Whitespace`] if `symbol` contains whitespace,
    /// 4. [`TrustMarkError::EmptySymbol`] if `symbol` is empty or starts with a joiner or a
    ///    variation selector,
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
            lightness: oklch.lightness.max(0.0).min(1.0),
            ..oklch
        }
    }

    /// An opaque ink colour for drawing [`symbol`](Self::symbol) over [`color`](Self::color)
    /// that reaches at least 4.5:1 WCAG AA contrast.
    ///
    /// It is `theme`'s `color.text` or `color.background`, or else black or white, as
    /// [`Theme::ink_on`] picks it.
    #[must_use]
    pub fn ink(&self, theme: &Theme) -> Color {
        let step = Theme::BACKGROUND_STEP;
        theme.paint(theme.ink_on(self.color.into(), step), step)
    }
}

/// Why [`TrustMark::new`] or [`TrustMark::from_oklch`] rejected a symbol or colour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustMarkError {
    /// The symbol is empty, or starts with a joiner or a variation selector.
    EmptySymbol,
    /// The symbol is longer than [`TrustMark::MAX_SYMBOL_BYTES`] bytes.
    SymbolTooLong {
        /// Number of bytes given.
        len: usize,
        /// The most bytes allowed.
        max: usize,
    },
    /// The symbol contains a control or another character that can't be seen, such as a line
    /// break, a bidi override or a zero-width space.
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
                f.write_str("a trust mark symbol must start with a visible character")
            }
            Self::SymbolTooLong { len, max } => {
                write!(
                    f,
                    "trust mark symbol is {len} bytes, more than the {max}-byte limit"
                )
            }
            Self::ControlCharacter => f.write_str(
                "a trust mark symbol can't contain controls or characters that can't be seen",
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
    if !symbol.chars().all(may_be_in_a_name) {
        return Err(TrustMarkError::ControlCharacter);
    }
    if symbol.chars().any(char::is_whitespace) {
        return Err(TrustMarkError::Whitespace);
    }
    if !valid_name(symbol) {
        return Err(TrustMarkError::EmptySymbol);
    }
    Ok(())
}

/// Whether a plugin's name could hold `c` between two letters.
fn may_be_in_a_name(c: char) -> bool {
    valid_name(&String::from_iter(['a', c, 'a']))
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

#[cfg(test)]
mod tests;
