//! The checks that `Theme::warnings` reports on colours: the WCAG AA ratios the base meets
//! (DESIGN §9, ADR 0060), and steps of the ladder of surfaces too close to tell apart
//! (ADR 0061).

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use super::{ColorToken, Resolved, Theme, Token, Warning};
use crate::{Color, Oklab};

/// Text needs 4.5 to 1 against what it's drawn on (WCAG 1.4.3), and the marks of data,
/// drawings and controls need 3 to 1 (WCAG 1.4.11). These colours are drawn on every step of the
/// ladder, step 4 under a selected row or a track in a dialog.
const ON_EVERY_STEP: [(ColorToken, f64); 6] = [
    (ColorToken::Text, 4.5),
    (ColorToken::TextMuted, 4.5),
    (ColorToken::AxisText, 4.5),
    (ColorToken::TextFaint, 3.0),
    (ColorToken::Border, 3.0),
    (ColorToken::Focus, 3.0),
];

/// The colours drawn on steps 0 to 3: the market, series and status colours, and the divider,
/// which only has to show faintly.
const ON_STEPS_TO_3: [(ColorToken, f64); 18] = [
    (ColorToken::UpText, 4.5),
    (ColorToken::DownText, 4.5),
    (ColorToken::Up, 3.0),
    (ColorToken::Down, 3.0),
    (ColorToken::Series1, 3.0),
    (ColorToken::Series2, 3.0),
    (ColorToken::Series3, 3.0),
    (ColorToken::Series4, 3.0),
    (ColorToken::Series5, 3.0),
    (ColorToken::Series6, 3.0),
    (ColorToken::Series7, 3.0),
    (ColorToken::Series8, 3.0),
    (ColorToken::Warning, 3.0),
    (ColorToken::Danger, 3.0),
    (ColorToken::Info, 3.0),
    (ColorToken::SelectedRowMark, 3.0),
    (ColorToken::Line, 3.0),
    (ColorToken::Divider, 1.2),
];

/// The colours of the chart's other marks, which are drawn on the background and on panels.
const ON_STEPS_TO_1: [ColorToken; 6] = [
    ColorToken::Crosshair,
    ColorToken::Accent,
    ColorToken::Neutral,
    ColorToken::Drawing,
    ColorToken::DrawingSelected,
    ColorToken::HandleOutline,
];

/// Colours on a fill of their own, on steps 0 to 3: the text of selected controls, the text on
/// the accent, and a handle's fill, which needs 3 to 1 against the outline that marks the handle
/// against the chart.
const ON_FILLS: [(ColorToken, ColorToken, f64); 7] = [
    (ColorToken::SelectedRowText, ColorToken::SelectedRow, 4.5),
    (ColorToken::SelectedRowUp, ColorToken::SelectedRow, 4.5),
    (ColorToken::SelectedRowDown, ColorToken::SelectedRow, 4.5),
    (
        ColorToken::SelectedOptionText,
        ColorToken::SelectedOption,
        4.5,
    ),
    (ColorToken::OnAccent, ColorToken::Accent, 4.5),
    (ColorToken::OnAccent, ColorToken::AccentHover, 4.5),
    (ColorToken::HandleFill, ColorToken::HandleOutline, 3.0),
];

/// The text of the title bar, on the chrome.
const ON_CHROME: [ColorToken; 2] = [ColorToken::Text, ColorToken::TextMuted];

/// One measurement of the check.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pair {
    /// The colour in front, such as text.
    pub(super) front: ColorToken,
    /// The colour behind it.
    pub(super) back: ColorToken,
    /// The step of the ladder both are drawn on.
    pub(super) step: u8,
    /// The least ratio.
    pub(super) minimum: f64,
}

/// Each pair the check measures.
pub(super) fn pairs() -> Vec<Pair> {
    let on_surfaces = [
        (0..=4, &ON_EVERY_STEP[..]),
        (0..=3, &ON_STEPS_TO_3[..]),
        (0..=1, &ON_STEPS_TO_1.map(|front| (front, 3.0))[..]),
    ];
    let mut pairs = Vec::new();
    for (steps, fronts) in on_surfaces {
        for step in steps {
            let back = ColorToken::surface(step);
            pairs.extend(fronts.iter().map(|&(front, minimum)| Pair {
                front,
                back,
                step,
                minimum,
            }));
        }
    }
    for step in 0..=3 {
        pairs.extend(ON_FILLS.map(|(front, back, minimum)| Pair {
            front,
            back,
            step,
            minimum,
        }));
    }
    pairs.extend(ON_CHROME.map(|front| Pair {
        front,
        back: ColorToken::Chrome,
        step: 1,
        minimum: 4.5,
    }));
    pairs
}

/// A warning for each pair below its ratio, with `color` giving a token's colour on a step. A
/// see-through colour behind is laid over the background first, and one in front over the
/// colour behind it; the background counts as opaque. A pair whose two colours are the same on
/// a higher step as on a lower one, such as the text on the accent, is warned about once.
pub(super) fn check(color: impl Fn(ColorToken, u8) -> Color) -> Vec<Warning> {
    let canvas = color(ColorToken::Background, 0);
    let mut measured = Vec::new();
    let mut warnings = Vec::new();
    for Pair {
        front,
        back,
        step,
        minimum,
    } in pairs()
    {
        let (front_color, back_color) = (color(front, step), color(back, step));
        let seen = (front, back, front_color, back_color);
        if measured.contains(&seen) {
            continue;
        }
        measured.push(seen);
        let behind = over(back_color, canvas);
        let ratio = contrast(over(front_color, behind), behind);
        if below_minimum(ratio, minimum) {
            warnings.push(Warning::LowContrast {
                front,
                back,
                step,
                ratio,
                minimum,
            });
        }
    }
    warnings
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
