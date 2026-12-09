//! The text forms of keys and signatures: hex, base64 and percent-encoding. Each is a few lines,
//! so the host writes them itself instead of taking a dependency for each.

use achart_abi::SignatureEncoding;
use alloc::string::String;
use alloc::vec::Vec;

/// The standard base64 alphabet (RFC 4648 §4).
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

const LOWER_HEX: &[u8; 16] = b"0123456789abcdef";
const UPPER_HEX: &[u8; 16] = b"0123456789ABCDEF";

/// `bytes` written in `encoding`.
pub(super) fn encode(bytes: &[u8], encoding: SignatureEncoding) -> String {
    match encoding {
        SignatureEncoding::LowerHex => hex(bytes, LOWER_HEX),
        SignatureEncoding::UpperHex => hex(bytes, UPPER_HEX),
        SignatureEncoding::Base64 => base64_encode(bytes),
    }
}

fn hex(bytes: &[u8], digits: &[u8; 16]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        text.push(symbol(digits, byte >> 4));
        text.push(symbol(digits, byte & 0xf));
    }
    text
}

/// The symbol for `value` in `symbols`, a hex or base64 alphabet. Callers pass a value below
/// the alphabet's length, so the `?` never shows.
fn symbol(symbols: &[u8], value: u8) -> char {
    symbols
        .get(usize::from(value))
        .copied()
        .map_or('?', char::from)
}

/// `bytes` in base64 with padding.
fn base64_encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|i| chunk.get(i).copied().unwrap_or(0));
        let group = (u32::from(a) << 16) + (u32::from(b) << 8) + u32::from(c);
        // A chunk of n bytes fills n + 1 characters, and `=` pads the group to 4.
        for i in 0..4 {
            if i <= chunk.len() {
                // The mask leaves 6 bits, all of them in the last byte.
                let [.., sextet] = ((group >> (18 - 6 * i)) & 0x3f).to_be_bytes();
                text.push(symbol(BASE64, sextet));
            } else {
                text.push('=');
            }
        }
    }
    text
}

/// The bytes `text` holds in base64 with padding, or `None` if it isn't that: a length that
/// isn't a multiple of 4, a character outside the alphabet, or padding anywhere but the end.
pub(super) fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let groups = bytes.len() / 4;
    let mut decoded = Vec::with_capacity(groups * 3);
    for (index, group) in bytes.chunks(4).enumerate() {
        let padding = group.iter().rev().take_while(|&&byte| byte == b'=').count();
        if padding > 2 || (padding > 0 && index + 1 != groups) {
            return None;
        }
        let mut value = 0_u32;
        for &byte in group.get(..4 - padding)? {
            let sextet = BASE64.iter().position(|&letter| letter == byte)?;
            value = (value << 6) + u32::try_from(sextet).ok()?;
        }
        value <<= 6 * padding;
        // `value` holds the group's 24 bits: 3 bytes, less one for each `=`.
        let [_, high, middle, low] = value.to_be_bytes();
        decoded.extend_from_slice([high, middle, low].get(..3 - padding)?);
    }
    Some(decoded)
}

/// Whether RFC 3986 leaves `byte` unreserved, so a query needs no escape for it.
pub(super) fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

/// `text` with each byte but the unreserved ones escaped as `%XX`, for a query parameter.
pub(super) fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if is_unreserved(byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(symbol(UPPER_HEX, byte >> 4));
            encoded.push(symbol(UPPER_HEX, byte & 0xf));
        }
    }
    encoded
}

#[cfg(test)]
mod tests;
