//! CSS font strings for `Command::Text`.

use alloc::string::String;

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
    let units = if scaled.is_finite() && (0.0..=1e15).contains(&scaled) {
        scaled as u64
    } else {
        0
    };
    let whole = units / 10_000;
    let mut frac = units % 10_000;
    push_u64(out, whole);
    if frac != 0 {
        out.push('.');
        let mut scale = 1_000;
        while frac != 0 && scale > 0 {
            let digit = u8::try_from(frac / scale).unwrap_or(0);
            out.push(char::from(b'0' + digit));
            frac %= scale;
            scale /= 10;
        }
    }
}

fn push_u64(out: &mut String, mut value: u64) {
    let mut buf = [b'0'; 20];
    let mut len = 0;
    loop {
        if let Some(slot) = buf.get_mut(len) {
            *slot = b'0' + u8::try_from(value % 10).unwrap_or(0);
            len += 1;
        }
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for &byte in buf.get(..len).unwrap_or_default().iter().rev() {
        out.push(char::from(byte));
    }
}

fn push_hex(out: &mut String, mut value: u32) {
    let mut buf = [b'0'; 8];
    let mut len = 0;
    loop {
        let nibble = u8::try_from(value & 0xf).unwrap_or(0);
        let hex = if nibble < 10 {
            b'0' + nibble
        } else {
            b'a' + (nibble - 10)
        };
        if let Some(slot) = buf.get_mut(len) {
            *slot = hex;
            len += 1;
        }
        value >>= 4;
        if value == 0 {
            break;
        }
    }
    for &byte in buf.get(..len).unwrap_or_default().iter().rev() {
        out.push(char::from(byte));
    }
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
                push_hex(out, u32::from(ch));
                out.push(' ');
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests;
