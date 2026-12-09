//! The JSON body the webhook gets. It's small and fixed, so it's written by hand rather than
//! with a JSON library in every copy of the plugin.

use achart_sdk::host::bus::Alert;

/// `{"time": <nanoseconds since the Unix epoch>, "text": "<text>"}`.
pub(crate) fn alert(alert: &Alert) -> String {
    format!(
        "{{\"time\":{},\"text\":\"{}\"}}",
        alert.time.0,
        escaped(&alert.text)
    )
}

/// `text` with the characters a JSON string can't hold as they are escaped (RFC 8259 §7).
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if c < ' ' => {
                // Below U+0020, so two hex digits after `\u00`.
                let code = u32::from(c);
                escaped.push_str("\\u00");
                for digit in [code >> 4, code & 0xf] {
                    escaped.push(char::from_digit(digit, 16).unwrap_or('0'));
                }
            }
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests;
