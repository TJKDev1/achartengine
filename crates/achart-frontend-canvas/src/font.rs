//! CSS font strings for `Command::Text`.

use alloc::string::String;

use achart_draw::Font;
use achart_draw::theme::Theme;

/// A text style in the current theme, before CSS quoting and rounding.
#[derive(Clone, Copy, Debug)]
pub struct CanvasFont<'a> {
    pub(crate) theme: &'a Theme,
    pub(crate) font: &'a Font,
    /// Numeric weight from 100 to 900.
    pub weight: u16,
    /// Size in CSS pixels, before the canvas transform.
    pub size: f32,
}

impl CanvasFont<'_> {
    /// The family names in preference order, including the generic fallback.
    #[must_use]
    pub fn families(&self) -> &[String] {
        self.theme.families(self.font)
    }

    /// Keeps the family list for a native canvas after the theme borrow ends.
    #[must_use]
    pub fn resolved(&self) -> Font {
        match self.font {
            Font::Token(token) => self.theme.font(*token),
            Font::Resolved(_) => self.font.clone(),
        }
    }

    pub(crate) fn key(&self) -> FontKey {
        FontKey {
            size_bits: self.size.to_bits(),
            css: css_font(self.weight, self.size, self.families()),
        }
    }
}

/// CSS rounds sizes to four decimal places. Native canvases use the exact size for hinting.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FontKey {
    size_bits: u32,
    pub(crate) css: String,
}

/// The CSS font for text of `weight` and `size` pixels in `families`, such as
/// `400 12px "Inter", system-ui, sans-serif`.
///
/// `families` is a font token's list as the theme resolves it. The generic families of ADR 0061
/// become CSS ones: `ui` is `system-ui, sans-serif`, `mono` is `ui-monospace, monospace` and
/// `serif` is `serif`. Every other name is a CSS string, so a name such as `Font Awesome 6`
/// reaches the browser as one family, and one with a quote, comma or line break in it can't end
/// the string early or break the font. An empty list, which the theme gives a font it has no value for,
/// draws in `ui`, since the browser ignores a font string with no family and keeps the last one.
pub(crate) fn css_font(weight: u16, size: f32, families: &[String]) -> String {
    let mut out = String::with_capacity(48);
    push_u64(&mut out, u64::from(weight));
    out.push(' ');
    push_px(&mut out, size);
    out.push_str("px ");
    if families.is_empty() {
        push_family(&mut out, "ui");
    } else {
        for (index, family) in families.iter().enumerate() {
            if index > 0 {
                out.push_str(", ");
            }
            push_family(&mut out, family);
        }
    }
    out
}

/// Writes `size` in pixels to up to four decimal places without pulling `f32` `flt2dec` into the
/// lite `.wasm` (#527).
fn push_px(out: &mut String, size: f32) {
    let scaled = libm::round(f64::from(size) * 10_000.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to a non-negative integer range that fits in u64"
    )]
    let units = if (0.0..=1e15).contains(&scaled) {
        scaled as u64
    } else {
        0
    };
    let whole = units / 10_000;
    let mut frac = units % 10_000;
    push_u64(out, whole);
    if frac != 0 {
        out.push('.');
        for scale in [1_000, 100, 10, 1] {
            if frac == 0 {
                break;
            }
            let digit = u8::try_from(frac / scale).unwrap_or(0);
            out.push(char::from(b'0' + digit));
            frac %= scale;
        }
    }
}

fn push_u64(out: &mut String, mut value: u64) {
    let mut buf = [b'0'; 20];
    let mut len = 0;
    for slot in &mut buf {
        *slot = b'0' + u8::try_from(value % 10).unwrap_or(0);
        len += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for &byte in buf.get(..len).unwrap_or_default().iter().rev() {
        out.push(char::from(byte));
    }
}

/// CSS colours use two hex digits per byte. Escaped control characters
/// (U+0000..U+001F and U+007F..U+009F) omit a leading zero.
pub(crate) fn push_hex(out: &mut String, byte: u8, padded: bool) {
    let digit = |n: u8| char::from(if n < 10 { b'0' + n } else { b'a' + (n - 10) });
    if padded || byte >= 16 {
        out.push(digit(byte >> 4));
    }
    out.push(digit(byte & 15));
}

/// Appends one family of a theme's font as CSS.
fn push_family(out: &mut String, family: &str) {
    match family {
        "ui" => out.push_str("system-ui, sans-serif"),
        "mono" => out.push_str("ui-monospace, monospace"),
        "serif" => out.push_str("serif"),
        name => push_css_string(out, name),
    }
}

/// Appends `text` as a CSS string. A quote or backslash is escaped, and a line break or other
/// control character, which can't stand in a CSS string as it is, goes in as its code point in
/// hex, ended by a space.
fn push_css_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            ch if ch.is_control() => {
                out.push('\\');
                push_hex(out, u8::try_from(ch).unwrap_or_default(), false);
                out.push(' ');
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests;
