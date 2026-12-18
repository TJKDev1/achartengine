//! Compile-time and runtime validation of colour and line-style settings (ADR 0061, ADR 0062).
//!
//! Both `const fn` checks in [`super::declare`] and runtime checks in [`super::decode`] and
//! [`super::Field::check_for`] call these functions, so compile-time and runtime validation stay
//! identical.

use achart_draw::theme::{ColorToken, DashToken};

use super::{LineStyle, colour_rgba};
use crate::manifest::valid_id;

/// The exact halfway tie to infinity for IEEE-754 `f64`: `(2^54 - 1) * 2^970`.
///
/// Because `f64::MAX` has an odd significand, round-to-nearest-even rounds this exact integer and
/// everything above it to `f64::INFINITY`, and everything strictly below it to a finite `f64`.
const OVERFLOW_HALFWAY: &[u8] = b"\
1797693134862315807937289714053034150799341327100378269361737789\
8044496829276475094664901797758720709633028641669288791094655554\
7851940402630657488671505820681908902000708383676273854845817711\
5317644757302700698555713669596228429148198608349364752927190741\
68444365510704342711559699508093042880177904174497792";

/// Whether `value` fits a colour field: `#rrggbb`, `#rrggbbaa`, CSS `oklch(...)`, a non-host-only
/// engine colour token `{color.*}`, or `plugin`'s own token `{plugin/<plugin>/<token>}`.
pub(super) const fn valid_colour(value: &str, plugin: Option<&str>) -> bool {
    if colour_rgba(value).is_some() || valid_oklch(value) {
        return true;
    }
    valid_colour_token(value, plugin)
}

/// Runtime counterpart to [`valid_colour`]: reuses `achart_draw::Color::parse` so runtime builds
/// such as the lite `.wasm` don't ship a second OKLCH parser alongside `achart-draw`'s.
pub(super) fn valid_colour_runtime(value: &str, plugin: Option<&str>) -> bool {
    if achart_draw::Color::parse(value).is_some() {
        return true;
    }
    valid_colour_token(value, plugin)
}

const fn valid_colour_token(value: &str, plugin: Option<&str>) -> bool {
    let Some(name) = strip_token_braces(value) else {
        return false;
    };
    if let Some(token) = ColorToken::from_name(name) {
        return !token.is_host_only();
    }
    valid_plugin_token(name, plugin)
}

/// Whether `value` fits a line-style field: `"solid"`, `"dashed"`, `"dotted"`, an engine dash
/// token `{dash.*}`, or `plugin`'s own token `{plugin/<plugin>/<token>}`.
pub(super) const fn valid_line_style(value: &str, plugin: Option<&str>) -> bool {
    if LineStyle::from_name(value).is_some() {
        return true;
    }
    let Some(name) = strip_token_braces(value) else {
        return false;
    };
    if DashToken::from_name(name).is_some() {
        return true;
    }
    valid_plugin_token(name, plugin)
}

/// The name inside `{...}`, if `value` starts with `{` and ends with `}`.
const fn strip_token_braces(value: &str) -> Option<&str> {
    let [b'{', inner @ .., b'}'] = value.as_bytes() else {
        return None;
    };
    match core::str::from_utf8(inner) {
        Ok(name) => Some(name),
        Err(_) => None,
    }
}

/// Whether `name` is `plugin/<plugin>/<token>` for `plugin` with valid id parts (ADR 0060).
const fn valid_plugin_token(name: &str, plugin: Option<&str>) -> bool {
    let Some(expected) = plugin else {
        return false;
    };
    if !valid_id(expected) {
        return false;
    }
    let Some(rest) = strip_prefix_bytes(name.as_bytes(), b"plugin/") else {
        return false;
    };
    let Some(after_owner) = strip_prefix_bytes(rest, expected.as_bytes()) else {
        return false;
    };
    let [b'/', token @ ..] = after_owner else {
        return false;
    };
    match core::str::from_utf8(token) {
        Ok(token) => valid_id(token),
        Err(_) => false,
    }
}

/// Whether `value` is a valid CSS `oklch(L C H)` or `oklch(L C H / A)` colour, matching
/// `achart_draw::Color::parse`.
pub(super) const fn valid_oklch(value: &str) -> bool {
    let Some(rest) = strip_prefix_ascii_ci(value.as_bytes(), b"oklch(") else {
        return false;
    };
    let [arguments @ .., b')'] = rest else {
        return false;
    };
    let lch = match split_once_byte(arguments, b'/') {
        Some((lch, alpha)) => {
            if !valid_fraction(trim_ascii_bytes(alpha)) {
                return false;
            }
            lch
        }
        None => arguments,
    };
    let Some((lightness, after_l)) = next_ws_token(lch) else {
        return false;
    };
    let Some((chroma, after_c)) = next_ws_token(after_l) else {
        return false;
    };
    let Some((hue, trailing)) = next_ws_token(after_c) else {
        return false;
    };
    if next_ws_token(trailing).is_some() {
        return false;
    }
    valid_fraction(lightness) && valid_fraction(chroma) && valid_hue(hue)
}

/// Whether `bytes` is a finite decimal, a percentage, or `none` (case-insensitive).
const fn valid_fraction(bytes: &[u8]) -> bool {
    if eq_ascii_ci(bytes, b"none") {
        return true;
    }
    let number = match bytes {
        [rest @ .., b'%'] => rest,
        _ => bytes,
    };
    valid_finite_decimal(number)
}

/// Whether `bytes` is a finite decimal in degrees, with or without `deg`, or `none`.
const fn valid_hue(bytes: &[u8]) -> bool {
    if eq_ascii_ci(bytes, b"none") {
        return true;
    }
    let number = match strip_suffix_ascii_ci(bytes, b"deg") {
        Some(rest) => rest,
        None => bytes,
    };
    valid_finite_decimal(number)
}

/// Mantissa scan state for [`valid_finite_decimal`].
struct Mantissa<'a> {
    saw_digit: bool,
    saw_nonzero: bool,
    leading_exp: i64,
    cmp: i8,
    threshold: &'a [u8],
    rest: &'a [u8],
}

/// Whether `bytes` is a finite decimal literal accepted by `achart-draw`'s theme float parser.
const fn valid_finite_decimal(bytes: &[u8]) -> bool {
    let rest = match bytes {
        [b'+' | b'-', tail @ ..] => tail,
        _ => bytes,
    };
    let mantissa = scan_mantissa(rest);
    if !mantissa.saw_digit {
        return false;
    }
    let exp = match mantissa.rest {
        [] => 0,
        [b'e' | b'E', tail @ ..] => match parse_exponent(tail) {
            Some(value) => value,
            None => return false,
        },
        _ => return false,
    };
    if !mantissa.saw_nonzero {
        return true;
    }
    let leading_exp = mantissa.leading_exp.saturating_add(exp);
    if leading_exp < 309 {
        true
    } else if leading_exp > 309 {
        false
    } else {
        mantissa.cmp < 0 || (mantissa.cmp == 0 && !mantissa.threshold.is_empty())
    }
}

/// Scans the digits and optional decimal point of a decimal literal, tracking its leading
/// base-10 exponent and streaming comparison against [`OVERFLOW_HALFWAY`].
const fn scan_mantissa(mut rest: &[u8]) -> Mantissa<'_> {
    let mut saw_digit = false;
    let mut saw_nonzero = false;
    let mut saw_dot = false;
    let mut leading_exp: i64 = 0;
    let mut cmp: i8 = 0;
    let mut threshold = OVERFLOW_HALFWAY;

    while let [byte, tail @ ..] = rest {
        if byte.is_ascii_digit() {
            saw_digit = true;
            if !saw_nonzero && *byte == b'0' {
                if saw_dot {
                    leading_exp = leading_exp.saturating_sub(1);
                }
            } else {
                saw_nonzero = true;
                if !saw_dot {
                    leading_exp = leading_exp.saturating_add(1);
                }
                if let [limit, next @ ..] = threshold {
                    cmp = advance_cmp(cmp, *byte, *limit);
                    threshold = next;
                }
            }
            rest = tail;
        } else if *byte == b'.' && !saw_dot {
            saw_dot = true;
            rest = tail;
        } else {
            break;
        }
    }
    Mantissa {
        saw_digit,
        saw_nonzero,
        leading_exp,
        cmp,
        threshold,
        rest,
    }
}

const fn advance_cmp(cmp: i8, a: u8, b: u8) -> i8 {
    if cmp != 0 {
        cmp
    } else if a < b {
        -1
    } else if a > b {
        1
    } else {
        0
    }
}

/// Parses an exponent `[+-]?digits`, saturating at `±i64::MAX`.
const fn parse_exponent(bytes: &[u8]) -> Option<i64> {
    let (negative, rest) = match bytes {
        [b'+', tail @ ..] => (false, tail),
        [b'-', tail @ ..] => (true, tail),
        _ => (false, bytes),
    };
    if rest.is_empty() {
        return None;
    }
    let mut value: i64 = 0;
    let mut scan = rest;
    while let [byte, tail @ ..] = scan {
        if !byte.is_ascii_digit() {
            return None;
        }
        let digit = (*byte - b'0') as i64;
        value = value.saturating_mul(10).saturating_add(digit);
        scan = tail;
    }
    Some(if negative { -value } else { value })
}

const fn is_ascii_ws(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0C' | b'\r')
}

const fn trim_ascii_bytes(mut bytes: &[u8]) -> &[u8] {
    while let [first, tail @ ..] = bytes {
        if is_ascii_ws(*first) {
            bytes = tail;
        } else {
            break;
        }
    }
    while let [init @ .., last] = bytes {
        if is_ascii_ws(*last) {
            bytes = init;
        } else {
            break;
        }
    }
    bytes
}

const fn strip_prefix_bytes<'a>(mut bytes: &'a [u8], mut prefix: &[u8]) -> Option<&'a [u8]> {
    while let [p, p_tail @ ..] = prefix {
        let [b, b_tail @ ..] = bytes else {
            return None;
        };
        if *b != *p {
            return None;
        }
        bytes = b_tail;
        prefix = p_tail;
    }
    Some(bytes)
}

const fn strip_prefix_ascii_ci<'a>(mut bytes: &'a [u8], mut prefix: &[u8]) -> Option<&'a [u8]> {
    while let [p, p_tail @ ..] = prefix {
        let [b, b_tail @ ..] = bytes else {
            return None;
        };
        if !b.eq_ignore_ascii_case(p) {
            return None;
        }
        bytes = b_tail;
        prefix = p_tail;
    }
    Some(bytes)
}

const fn strip_suffix_ascii_ci<'a>(mut bytes: &'a [u8], mut suffix: &[u8]) -> Option<&'a [u8]> {
    while let [s_init @ .., s] = suffix {
        let [b_init @ .., b] = bytes else {
            return None;
        };
        if !b.eq_ignore_ascii_case(s) {
            return None;
        }
        bytes = b_init;
        suffix = s_init;
    }
    Some(bytes)
}

const fn eq_ascii_ci(mut left: &[u8], mut right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    while let ([a, left_tail @ ..], [b, right_tail @ ..]) = (left, right) {
        if !a.eq_ignore_ascii_case(b) {
            return false;
        }
        left = left_tail;
        right = right_tail;
    }
    true
}

const fn split_once_byte(bytes: &[u8], sep: u8) -> Option<(&[u8], &[u8])> {
    let mut rest = bytes;
    let mut pos = 0;
    while let [first, tail @ ..] = rest {
        if *first == sep {
            let Some((left, right)) = bytes.split_at_checked(pos) else {
                return None;
            };
            let [_, after @ ..] = right else {
                return None;
            };
            return Some((left, after));
        }
        pos += 1;
        rest = tail;
    }
    None
}

const fn next_ws_token(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let mut rest = bytes;
    while let [first, tail @ ..] = rest {
        if is_ascii_ws(*first) {
            rest = tail;
        } else {
            break;
        }
    }
    if rest.is_empty() {
        return None;
    }
    let mut scan = rest;
    let mut len = 0;
    while let [first, tail @ ..] = scan {
        if is_ascii_ws(*first) {
            break;
        }
        len += 1;
        scan = tail;
    }
    rest.split_at_checked(len)
}

#[cfg(test)]
mod tests;
