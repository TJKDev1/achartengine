//! The checks that `Theme::warnings` reports on colours: the WCAG AA ratios the base meets
//! (DESIGN §9, ADR 0060), and steps of the ladder of surfaces too close to tell apart
//! (ADR 0061).

use alloc::vec::Vec;

use super::token_map::TokenMap;
use super::{ColorToken, Resolved, Theme, Token, Warning};
use crate::{Color, Oklab, Paint};

/// The contrast text needs with what it's drawn on (WCAG 1.4.3).
const MIN_TEXT_CONTRAST: f64 = 4.5;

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

/// The colours drawn on steps 0 to 3: the market, series and status colours, the live mark,
/// and the divider, which only has to show faintly. A candle's body may be see-through, for a
/// hollow candle, so only its border and wick count.
const ON_STEPS_TO_3: [(ColorToken, f64); 23] = [
    (ColorToken::UpText, 4.5),
    (ColorToken::DownText, 4.5),
    (ColorToken::Up, 3.0),
    (ColorToken::Down, 3.0),
    (ColorToken::CandleUpBorder, 3.0),
    (ColorToken::CandleUpWick, 3.0),
    (ColorToken::CandleDownBorder, 3.0),
    (ColorToken::CandleDownWick, 3.0),
    (ColorToken::Live, 3.0),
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
/// the accent and on a danger fill, and a handle's fill, which needs 3 to 1 against the outline that marks the handle
/// against the chart.
const ON_FILLS: [(ColorToken, ColorToken, f64); 8] = [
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
    // The label of a button filled with the danger colour, such as the plugin manager's Remove.
    (ColorToken::OnAccent, ColorToken::Danger, 4.5),
    (ColorToken::HandleFill, ColorToken::HandleOutline, 3.0),
];

/// The text of the title bar, on the chrome.
const ON_CHROME: [ColorToken; 2] = [ColorToken::Text, ColorToken::TextMuted];

/// The command palette's text and outlines on its own surface, which may be no step of the ladder,
/// and its text on a selected row. The palette is on the step trust screens are on (ADR 0075,
/// ADR 0103).
const ON_PALETTE: [(ColorToken, ColorToken, f64); 3] = [
    (ColorToken::PaletteText, ColorToken::PaletteSurface, 4.5),
    (ColorToken::PaletteText, ColorToken::PaletteSelectedRow, 4.5),
    (ColorToken::Border, ColorToken::PaletteSurface, 3.0),
];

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

/// Each pair the check measures, with the command palette on step `palette_step`.
pub(super) fn pairs(palette_step: u8) -> Vec<Pair> {
    let mut pairs = Vec::new();
    for step in 0..=4 {
        let back = ColorToken::surface(step);
        for &(front, minimum) in &ON_EVERY_STEP {
            pairs.push(Pair {
                front,
                back,
                step,
                minimum,
            });
        }
        if step <= 3 {
            for &(front, minimum) in &ON_STEPS_TO_3 {
                pairs.push(Pair {
                    front,
                    back,
                    step,
                    minimum,
                });
            }
        }
        if step <= 1 {
            for front in ON_STEPS_TO_1 {
                pairs.push(Pair {
                    front,
                    back,
                    step,
                    minimum: 3.0,
                });
            }
        }
    }
    for step in 0..=3 {
        for (front, back, minimum) in ON_FILLS {
            pairs.push(Pair {
                front,
                back,
                step,
                minimum,
            });
        }
    }
    for front in ON_CHROME {
        pairs.push(Pair {
            front,
            back: ColorToken::Chrome,
            step: 1,
            minimum: 4.5,
        });
    }
    for (front, back, minimum) in ON_PALETTE {
        pairs.push(Pair {
            front,
            back,
            step: palette_step,
            minimum,
        });
    }
    pairs
}

/// A warning for each pair below its ratio, with `color` giving a token's colour on a step and the
/// command palette on step `palette_step`.
///
/// A see-through colour behind is laid over what it is drawn on ([`ground`]) first, and one in front
/// over the colour behind it. A pair whose two colours are the same on a higher step as on a lower
/// one, such as the text on the accent, is warned about once.
pub(super) fn check(palette_step: u8, color: impl Fn(ColorToken, u8) -> Color) -> Vec<Warning> {
    let mut measured = Vec::new();
    let mut warnings = Vec::new();
    for Pair {
        front,
        back,
        step,
        minimum,
    } in pairs(palette_step)
    {
        let front_color = color(front, step);
        let behind = over(color(back, step), ground(back, step, &color));
        let seen = (front, back, front_color, behind);
        if measured.contains(&seen) {
            continue;
        }
        measured.push(seen);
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

/// What `back` is drawn on when it is on `step`, as an opaque colour, with `color` giving a token's
/// colour on a step. A surface lies on the background, which counts as opaque, the palette's selected row
/// on the palette, and any other fill on the surface of its step.
fn ground(back: ColorToken, step: u8, color: &impl Fn(ColorToken, u8) -> Color) -> Color {
    let canvas = color(ColorToken::Background, 0);
    let is_panel = matches!(back, ColorToken::Chrome | ColorToken::PaletteSurface);
    if back.is_surface() || is_panel {
        canvas
    } else if back == ColorToken::PaletteSelectedRow {
        over(color(ColorToken::PaletteSurface, step), canvas)
    } else {
        over(color(ColorToken::surface(step), step), canvas)
    }
}

/// The paint for text on `fill`, which lies over `surface`, with `color` giving a token's colour:
/// see [`Theme::ink_on`](super::Theme::ink_on).
pub(super) fn ink(fill: Color, surface: Color, color: impl Fn(ColorToken) -> Color) -> Paint {
    let fill = over(fill, surface);
    let readable = |token| {
        let ink = color(token);
        // A see-through ink counts as unreadable, since what lies under it shows.
        if ink.a == u8::MAX {
            contrast(ink, fill)
        } else {
            0.0
        }
    };
    let (text, background) = (readable(ColorToken::Text), readable(ColorToken::Background));
    if !below_minimum(text.max(background), MIN_TEXT_CONTRAST) {
        return Paint::Token(if text > background {
            ColorToken::Text
        } else {
            ColorToken::Background
        });
    }
    // Every opaque colour has at least sqrt(21), about 4.58 to 1, against one of the two.
    let black = Color::rgb(0, 0, 0);
    let white = Color::rgb(255, 255, 255);
    if contrast(black, fill) >= contrast(white, fill) {
        Paint::Color(black)
    } else {
        Paint::Color(white)
    }
}

/// The least distance in OKLab between a mark of live or paper trading and any other colour.
const LEAST_MARK_DISTANCE: f64 = 0.1;

/// The least difference of hue between the live mark and a colourful colour, in degrees.
const LEAST_MARK_HUE: f64 = 30.0;

/// The chroma above which a colour counts as colourful, so its hue shows.
const COLOURFUL: f64 = 0.04;

/// Whether the live and paper marks stand apart: at least [`LEAST_MARK_DISTANCE`] in OKLab from
/// each other and from every visible colour on steps 0 to 3, and a colourful live mark at least
/// [`LEAST_MARK_HUE`] from every colourful hue (ADR 0061). A grey live mark has no hue to
/// compare. `color` gives a token's colour on a step.
///
/// Paper may lie close to a control's outline. Both are greys between the surfaces and the text,
/// where an outline at 3 to 1 leaves no room for a third, and paper is a filled, labelled mark.
pub(super) fn marks_apart(color: impl Fn(ColorToken, u8) -> Color) -> bool {
    let live = color(ColorToken::Live, 0).to_oklab();
    let paper = color(ColorToken::Paper, 0).to_oklab();
    let far = |a, b| !too_close_to_mark(distance(a, b));
    if !far(live, paper) {
        return false;
    }
    let live_hue = Some(live.to_oklch()).filter(|live| is_colourful(live.chroma));
    for token in ColorToken::ALL {
        if token.is_host_only() {
            continue;
        }
        for step in 0..=Theme::TOP_STEP {
            let raw = color(token, step);
            if raw.a == 0 {
                continue;
            }
            let other = raw.to_oklab();
            let outline = matches!(token, ColorToken::Border | ColorToken::SelectedOptionEdge);
            if !far(live, other) || (!outline && !far(paper, other)) {
                return false;
            }
            if let Some(live_lch) = live_hue {
                let other_hue = other.to_oklch();
                if is_colourful(other_hue.chroma) && !hue_apart(live_lch.hue, other_hue.hue) {
                    return false;
                }
            }
        }
    }
    true
}

/// Whether a colour of `chroma` is colourful enough for its hue to show. [`COLOURFUL`] itself
/// counts as grey.
pub(super) fn is_colourful(chroma: f64) -> bool {
    chroma > COLOURFUL
}

/// Whether two colours `distance` apart in OKLab are too close for a mark.
pub(super) fn too_close_to_mark(distance: f64) -> bool {
    distance < LEAST_MARK_DISTANCE
}

/// Whether hues `a` and `b`, in degrees from 0 to 360, lie at least [`LEAST_MARK_HUE`] apart
/// around the circle.
pub(super) fn hue_apart(a: f64, b: f64) -> bool {
    let difference = (a - b).abs();
    difference.min(360.0 - difference) >= LEAST_MARK_HUE
}

/// The least distance in OKLab between neighbouring steps of the ladder, below which they're
/// hard to tell apart.
const LEAST_STEP: f64 = 0.01;

/// A warning for each step of the ladder in `table` closer than [`LEAST_STEP`] to the one under
/// it. Each step is laid over the background first.
pub(super) fn ladder(table: &TokenMap<Resolved>) -> Vec<Warning> {
    let color = |step| color_or_black(table, ColorToken::surface(step));
    let canvas = color(0);
    let mut warnings = Vec::new();
    for step in 1..=Theme::LAST_STEP {
        let under = over(color(step - 1), canvas).to_oklab();
        if too_close(distance(under, over(color(step), canvas).to_oklab())) {
            warnings.push(Warning::FlatLadder { step });
        }
    }
    warnings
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
fn color_or_black(table: &TokenMap<Resolved>, token: ColorToken) -> Color {
    match table.get(Token::Color(token)) {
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
pub(crate) fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// WCAG 2's relative luminance of an sRGB colour, from 0 (black) to 1 (white).
fn luminance(color: Color) -> f64 {
    let linear = crate::oklch::linear_from_byte;
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/// `front` laid over `back`, blended in sRGB as frontends blend. The result is opaque, and so is
/// `back` as far as this is concerned.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a blend of two bytes lies from 0 to 255 and is rounded"
)]
pub(super) fn over(front: Color, back: Color) -> Color {
    let opacity = f64::from(front.a) / 255.0;
    let blend =
        |f: u8, b: u8| libm::round(f64::from(f) * opacity + f64::from(b) * (1.0 - opacity)) as u8;
    Color::rgb(
        blend(front.r, back.r),
        blend(front.g, back.g),
        blend(front.b, back.b),
    )
}
