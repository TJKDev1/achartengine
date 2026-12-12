//! CSS font strings for `Command::Text`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The CSS font for text of `weight` and `size` pixels in `families`, such as
/// `400 12px "Inter", system-ui, sans-serif`.
///
/// `families` is a font token's list as the theme resolves it. The generic families of ADR 0061
/// become CSS ones: `ui` is `system-ui, sans-serif`, `mono` is `ui-monospace, monospace` and
/// `serif` is `serif`. Every other name is quoted, so a name such as `Font Awesome 6` reaches
/// the browser as one family. An empty list, which the theme gives a font it has no value for,
/// draws in `ui`, since the browser ignores a font string with no family and keeps the last one.
pub(crate) fn css_font(weight: u16, size: f32, families: &[String]) -> String {
    let families: Vec<String> = if families.is_empty() {
        Vec::from([css_family("ui")])
    } else {
        families.iter().map(|family| css_family(family)).collect()
    };
    format!("{weight} {size}px {}", families.join(", "))
}

/// One family of a theme's font as CSS.
fn css_family(family: &str) -> String {
    match family {
        "ui" => String::from("system-ui, sans-serif"),
        "mono" => String::from("ui-monospace, monospace"),
        "serif" => String::from("serif"),
        name => format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\"")),
    }
}

#[cfg(test)]
mod tests;
