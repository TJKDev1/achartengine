//! The checks that `Theme::warnings` reports on colours: the WCAG AA ratios the base meets
//! (DESIGN §9, ADR 0060), and steps of the ladder of surfaces too close to tell apart
//! (ADR 0061).

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use super::{ColorToken, Resolved, Theme, Token, Warning};
use crate::{Color, Oklab};

/// Text needs 4.5 to 1 against what it's drawn on (WCAG 1.4.3), and the marks of data,
/// drawings and controls need 3 to 1 (WCAG 1.4.11).
const TEXT: [ColorToken; 2] = [ColorToken::Text, ColorToken::TextMuted];

/// The colours of marks, which need 3 to 1 on the background and the surface.
const MARKS: [ColorToken; 10] = [
    ColorToken::Border,
    ColorToken::Crosshair,
    ColorToken::Accent,
    ColorToken::Up,
    ColorToken::Down,
    ColorToken::Line,
    ColorToken::Neutral,
    ColorToken::Drawing,
    ColorToken::DrawingSelected,
    ColorToken::HandleOutline,
];

/// What text and marks are drawn on.
const BACKS: [ColorToken; 2] = [ColorToken::Background, ColorToken::Surface1];

/// Each pair the check measures: the colour in front, the one behind it, and the least ratio.
pub(super) fn pairs() -> Vec<(ColorToken, ColorToken, f64)> {
    let mut pairs = Vec::new();
    for back in BACKS {
        pairs.extend(TEXT.map(|front| (front, back, 4.5)));
        pairs.extend(MARKS.map(|front| (front, back, 3.0)));
    }
    pairs.push((ColorToken::OnAccent, ColorToken::Accent, 4.5));
    // A handle's outline marks it against the chart, so its fill needs 3 to 1 against the
    // outline.
    pairs.push((ColorToken::HandleFill, ColorToken::HandleOutline, 3.0));
    pairs
}

/// A warning for each pair in `table` below its ratio. A see-through colour behind is laid over
/// the background first, and one in front over the colour behind it; the background counts as
/// opaque.
pub(super) fn check(table: &BTreeMap<Token, Resolved>) -> Vec<Warning> {
    let color = |token| color_or_black(table, token);
    let canvas = color(ColorToken::Background);
    pairs()
        .into_iter()
        .filter_map(|(front, back, minimum)| {
            let behind = over(color(back), canvas);
            let ratio = contrast(over(color(front), behind), behind);
            below_minimum(ratio, minimum).then_some(Warning::LowContrast {
                front,
                back,
                ratio,
                minimum,
            })
        })
        .collect()
}

/// The least distance in OKLab between neighbouring steps of the ladder, below which they're
/// hard to tell apart.
const LEAST_STEP: f64 = 0.01;

/// A warning for each step of the ladder in `table` closer than [`LEAST_STEP`] to the one under
/// it. Each step is laid over the background first.
pub(super) fn ladder(table: &BTreeMap<Token, Resolved>) -> Vec<Warning> {
    let color = |step| color_or_black(table, ColorToken::surface(step));
    let canvas = color(0);
    (1..=Theme::TOP_STEP + 1)
        .filter(|&step| {
            let under = over(color(step - 1), canvas).to_oklab();
            too_close(distance(under, over(color(step), canvas).to_oklab()))
        })
        .map(|step| Warning::FlatLadder { step })
        .collect()
}

/// Whether neighbouring steps `distance` apart are too close to tell apart. Exactly
/// [`LEAST_STEP`] apart is far enough.
pub(super) fn too_close(distance: f64) -> bool {
    distance < LEAST_STEP
}

/// The distance between two colours in OKLab, leaving out their opacity.
pub(super) fn distance(a: Oklab, b: Oklab) -> f64 {
    let (lightness, green_red, blue_yellow) = (b.lightness - a.lightness, b.a - a.a, b.b - a.b);
    libm::sqrt(lightness * lightness + green_red * green_red + blue_yellow * blue_yellow)
}

/// Whether `ratio` falls short of `minimum`. A ratio of exactly the minimum meets it.
pub(super) fn below_minimum(ratio: f64, minimum: f64) -> bool {
    ratio < minimum
}

/// The colour of `token` in `table`, or black if it has none.
fn color_or_black(table: &BTreeMap<Token, Resolved>, token: ColorToken) -> Color {
    match table.get(&Token::Color(token)) {
        Some(Resolved::Color(color)) => *color,
        Some(
            Resolved::Length(_)
            | Resolved::Duration(_)
            | Resolved::Number(_)
            | Resolved::Font(_)
            | Resolved::Weight(_)
            | Resolved::Dash(_),
        )
        | None => Color::rgb(0, 0, 0),
    }
}

/// WCAG 2's contrast ratio between two opaque colours, from 1 (the same) to 21 (black on white).
pub(super) fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// WCAG 2's relative luminance of an sRGB colour, from 0 (black) to 1 (white).
fn luminance(color: Color) -> f64 {
    let linear = |channel: u8| {
        let c = f64::from(channel) / 255.0;
        if c <= 0.040_45 {
            c / 12.92
        } else {
            libm::pow((c + 0.055) / 1.055, 2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/// `front` laid over `back`, blended in sRGB as frontends blend. The result is opaque, and so is
/// `back` as far as this is concerned.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a blend of two bytes lies from 0 to 255 and is rounded"
)]
fn over(front: Color, back: Color) -> Color {
    let opacity = f64::from(front.a) / 255.0;
    let blend =
        |f: u8, b: u8| libm::round(f64::from(f) * opacity + f64::from(b) * (1.0 - opacity)) as u8;
    Color::rgb(
        blend(front.r, back.r),
        blend(front.g, back.g),
        blend(front.b, back.b),
    )
}
