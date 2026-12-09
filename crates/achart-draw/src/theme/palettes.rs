//! The colours of the built-in palettes.
//!
//! Each palette is a `match` over every [`ColorToken`], so adding a token doesn't compile until
//! every palette has a colour for it. The contrast test in `theme/tests.rs` checks the WCAG AA
//! ratios the token docs promise.

use super::ColorToken;
use crate::Color;

/// The opacity of the fills drawn under lines and between a line and its baseline: a quarter.
const FILL_ALPHA: u8 = 64;

/// The opacity of neutral areas, such as a volume profile, which nothing is drawn behind: a half.
const NEUTRAL_FILL_ALPHA: u8 = 128;

/// Dark text on white, with teal and red for up and down.
pub(super) const fn light(token: ColorToken) -> Color {
    const UP: Color = hex(0x08_80_6f);
    const DOWN: Color = hex(0xd3_2f_2f);
    const LINE: Color = hex(0x29_62_ff);
    const NEUTRAL: Color = hex(0x66_77_80);
    // A dark amber, as the dark palette's orange has a contrast of 2.2 on white, and redder
    // oranges look like the down colour.
    const DRAWING: Color = hex(0xb2_6a_00);
    match token {
        ColorToken::Background | ColorToken::OnAccent | ColorToken::HandleFill => hex(0xff_ff_ff),
        ColorToken::Surface => hex(0xf3_f4_f6),
        ColorToken::Text => hex(0x13_17_22),
        ColorToken::TextMuted | ColorToken::Crosshair => hex(0x5b_5f_6b),
        ColorToken::Border => hex(0x80_84_8f),
        ColorToken::Grid => hex(0xee_f0_f3),
        ColorToken::Accent
        | ColorToken::Line
        | ColorToken::DrawingSelected
        | ColorToken::HandleOutline => LINE,
        ColorToken::Up => UP,
        ColorToken::Down => DOWN,
        ColorToken::UpFill => with_alpha(UP, FILL_ALPHA),
        ColorToken::DownFill => with_alpha(DOWN, FILL_ALPHA),
        ColorToken::AreaFill => with_alpha(LINE, FILL_ALPHA),
        ColorToken::Neutral => NEUTRAL,
        ColorToken::NeutralFill => with_alpha(NEUTRAL, NEUTRAL_FILL_ALPHA),
        ColorToken::Drawing => DRAWING,
    }
}

/// Light text on a dark blue-grey, with teal and red for up and down. The default palette.
pub(super) const fn dark(token: ColorToken) -> Color {
    const UP: Color = hex(0x26_a6_9a);
    const DOWN: Color = hex(0xef_53_50);
    const LINE: Color = hex(0x5b_8c_ff);
    const NEUTRAL: Color = hex(0x8a_9b_a5);
    const DRAWING: Color = hex(0xff_98_00);
    match token {
        ColorToken::Background | ColorToken::OnAccent | ColorToken::HandleFill => hex(0x13_17_22),
        ColorToken::Surface => hex(0x1e_22_2d),
        ColorToken::Text => hex(0xd1_d4_dc),
        ColorToken::TextMuted | ColorToken::Crosshair => hex(0x95_98_a1),
        ColorToken::Border => hex(0x78_7b_86),
        ColorToken::Grid => hex(0x2a_2e_39),
        ColorToken::Accent
        | ColorToken::Line
        | ColorToken::DrawingSelected
        | ColorToken::HandleOutline => LINE,
        ColorToken::Up => UP,
        ColorToken::Down => DOWN,
        ColorToken::UpFill => with_alpha(UP, FILL_ALPHA),
        ColorToken::DownFill => with_alpha(DOWN, FILL_ALPHA),
        ColorToken::AreaFill => with_alpha(LINE, FILL_ALPHA),
        ColorToken::Neutral => NEUTRAL,
        ColorToken::NeutralFill => with_alpha(NEUTRAL, NEUTRAL_FILL_ALPHA),
        ColorToken::Drawing => DRAWING,
    }
}

/// The light palette with blue and vermilion for up and down, from Okabe and Ito's palette, which
/// people with any of the common kinds of colour blindness can tell apart. Red and green, which
/// the other palettes use, look alike to the 1 in 12 men with red-green colour blindness.
pub(super) const fn color_blind(token: ColorToken) -> Color {
    const UP: Color = hex(0x00_72_b2);
    const DOWN: Color = hex(0xd5_5e_00);
    const LINE: Color = hex(0x00_00_00);
    const NEUTRAL: Color = hex(0x6f_6f_6f);
    // Okabe and Ito's bluish green, so drawings don't look like the blue and vermilion data.
    const DRAWING: Color = hex(0x00_9e_73);
    match token {
        ColorToken::Accent
        | ColorToken::Up
        | ColorToken::DrawingSelected
        | ColorToken::HandleOutline => UP,
        ColorToken::Line => LINE,
        ColorToken::Down => DOWN,
        ColorToken::UpFill => with_alpha(UP, FILL_ALPHA),
        ColorToken::DownFill => with_alpha(DOWN, FILL_ALPHA),
        ColorToken::AreaFill => with_alpha(LINE, FILL_ALPHA),
        ColorToken::Neutral => NEUTRAL,
        ColorToken::NeutralFill => with_alpha(NEUTRAL, NEUTRAL_FILL_ALPHA),
        ColorToken::Drawing => DRAWING,
        // Only the colours of data, drawings and the accent differ from the light palette.
        ColorToken::Background
        | ColorToken::Surface
        | ColorToken::Text
        | ColorToken::TextMuted
        | ColorToken::Border
        | ColorToken::Grid
        | ColorToken::Crosshair
        | ColorToken::OnAccent
        | ColorToken::HandleFill => light(token),
    }
}

/// An opaque colour from a hex number such as `0x13_17_22`, as CSS writes `#131722`.
const fn hex(rgb: u32) -> Color {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color::rgb(r, g, b)
}

/// `color` with opacity `a`.
const fn with_alpha(color: Color, a: u8) -> Color {
    Color { a, ..color }
}
