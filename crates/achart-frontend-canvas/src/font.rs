//! CSS font strings for `Command::Text`.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The weight text draws in. `Command::Text` has no weight until ADR 0061's weight tokens land
/// (#266), so this is `weight.text`'s default, the regular weight the wgpu frontend draws.
pub(crate) const TEXT_WEIGHT: u16 = 400;

/// The families text draws in, as a theme writes a font (ADR 0061). `Command::Text` has no font
/// until #266, so this is `font.ui`'s default: Inter, which the wgpu frontend ships, then the
/// system's interface font.
pub(crate) const TEXT_FAMILIES: &str = "Inter, ui";

/// The CSS font for text of `weight` and `size` pixels in `families`, such as
/// `400 12px "Inter", system-ui, sans-serif`.
///
/// `families` is a comma-separated list as a theme writes it. The generic families of ADR 0061
/// become CSS ones: `ui` is `system-ui, sans-serif`, `mono` is `ui-monospace, monospace` and
/// `serif` is `serif`. Every other name is quoted, so a name such as `Font Awesome 6` reaches
/// the browser as one family.
pub(crate) fn css_font(weight: u16, size: f32, families: &str) -> String {
    let families: Vec<String> = families
        .split(',')
        .map(str::trim)
        .filter(|family| !family.is_empty())
        .map(css_family)
        .collect();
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
