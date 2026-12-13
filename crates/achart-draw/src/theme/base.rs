//! The engine's base, which gives every token a value in each mode, and the built-in
//! `color-blind` layer (ADR 0060).
//!
//! The base is a `match` over every token, so adding a token doesn't compile until it has a base
//! value. Most values are written in terms of the knobs, so setting a knob moves every token that
//! follows it. The greys are mixes from `knob.canvas` toward `knob.ink`, with amounts picked to
//! land as close to the palettes of ADR 0039 as OKLab steps allow. The tests in `theme/tests.rs`
//! check that every value parses and resolves without the layers, and the contrast ratios that
//! [`ColorToken`] promises.

use alloc::collections::BTreeMap;

use super::{
    ColorToken, DashToken, FontToken, Knob, Layer, LengthToken, Mode, MotionToken, Token, Value,
    WeightToken,
};

/// The base's value for `token` in `mode`, as written.
pub(super) const fn text(token: Token, mode: Mode) -> &'static str {
    match token {
        Token::Color(token) => color(token, mode),
        Token::Length(token) => length(token),
        Token::Motion(token) => motion(token),
        Token::Knob(knob) => self::knob(knob, mode),
        Token::Font(token) => font(token),
        Token::Weight(token) => weight(token),
        Token::Dash(token) => dash(token),
    }
}

/// The base's values for `mode`, parsed.
pub(super) fn values(mode: Mode) -> BTreeMap<Token, Value> {
    Token::all()
        .filter_map(|token| {
            Some((
                token,
                Value::parse_for(token.kind(), text(token, mode)).ok()?,
            ))
        })
        .collect()
}

/// The base's colour for `token`, which is the same in both modes where it is written in terms of
/// the knobs and other tokens.
const fn color(token: ColorToken, mode: Mode) -> &'static str {
    match token {
        ColorToken::Background => "{knob.canvas}",
        ColorToken::Text => "{knob.ink}",
        // The ladder: step n is n * 0.04 of the way to the ink in light mode and n * 0.07 in
        // dark, so step 1 is the surface of ADR 0039's palettes.
        ColorToken::Surface1 => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, 0.04 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.07 * {knob.contrast})",
        ),
        ColorToken::Surface2 => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, 0.08 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.14 * {knob.contrast})",
        ),
        ColorToken::Surface3 => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, 0.12 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.21 * {knob.contrast})",
        ),
        ColorToken::Surface4 => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, 0.16 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.28 * {knob.contrast})",
        ),
        ColorToken::Grid => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, 0.06 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.14 * {knob.contrast})",
        ),
        ColorToken::Border => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, 0.49 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.57 * {knob.contrast})",
        ),
        ColorToken::TextMuted => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, 0.65 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.71 * {knob.contrast})",
        ),
        ColorToken::Crosshair => "{color.text-muted}",
        ColorToken::Accent | ColorToken::Line => by_mode(mode, "#2962ff", "#5b8cff"),
        ColorToken::OnAccent | ColorToken::HandleFill => "{color.background}",
        ColorToken::DrawingSelected | ColorToken::HandleOutline => "{color.accent}",
        ColorToken::Up => by_mode(mode, "#08806f", "#26a69a"),
        ColorToken::Down => by_mode(mode, "#d32f2f", "#ef5350"),
        ColorToken::Neutral => by_mode(mode, "#667780", "#8a9ba5"),
        // In light mode a dark amber, as the dark mode's orange has a contrast of 2.2 on white,
        // and redder oranges look like the down colour.
        ColorToken::Drawing => by_mode(mode, "#b26a00", "#ff9800"),
        ColorToken::UpFill => "alpha({color.up}, {knob.fill-opacity})",
        ColorToken::DownFill => "alpha({color.down}, {knob.fill-opacity})",
        ColorToken::AreaFill => "alpha({color.line}, {knob.fill-opacity})",
        // Nothing is drawn behind neutral areas such as a volume profile, so they take twice the
        // opacity of the other fills.
        ColorToken::NeutralFill => "alpha({color.neutral}, 2 * {knob.fill-opacity})",
    }
}

/// `light` in light mode and `dark` in dark mode.
const fn by_mode(mode: Mode, light: &'static str, dark: &'static str) -> &'static str {
    match mode {
        Mode::Light => light,
        Mode::Dark => dark,
    }
}

/// The lengths, the same in both modes.
const fn length(token: LengthToken) -> &'static str {
    match token {
        LengthToken::LineWidth | LengthToken::DrawingWidth => "2 * {knob.weight}",
        LengthToken::ThinLineWidth => "1 * {knob.weight}",
        // A theme with hairlines shouldn't thin the focus ring, so it doesn't follow the knob.
        LengthToken::FocusWidth => "2",
        LengthToken::TextSize => "12 * {knob.text-scale}",
        LengthToken::SmallTextSize => "10 * {knob.text-scale}",
        LengthToken::LargeTextSize => "16 * {knob.text-scale}",
        LengthToken::SmallSpace => "4 * {knob.density}",
        LengthToken::MediumSpace => "8 * {knob.density}",
        LengthToken::LargeSpace => "16 * {knob.density}",
        LengthToken::SmallRadius => "2 * {knob.roundness}",
        LengthToken::MediumRadius => "4 * {knob.roundness}",
    }
}

/// The durations, the same in both modes.
const fn motion(token: MotionToken) -> &'static str {
    match token {
        MotionToken::Fast => "100 * {knob.motion}",
        MotionToken::Normal => "200 * {knob.motion}",
        MotionToken::Slow => "300 * {knob.motion}",
    }
}

/// The fonts, the same in both modes.
const fn font(token: FontToken) -> &'static str {
    match token {
        FontToken::Ui => "Inter, ui",
        FontToken::Mono => "mono",
        FontToken::Axis => "{font.ui}",
    }
}

/// The weights, the same in both modes.
const fn weight(token: WeightToken) -> &'static str {
    match token {
        WeightToken::Text => "400",
        WeightToken::Strong => "600",
        WeightToken::Selected => "{weight.strong}",
    }
}

/// The dashes: every line is solid in both modes.
const fn dash(token: DashToken) -> &'static str {
    match token {
        DashToken::Grid
        | DashToken::Crosshair
        | DashToken::Drawing
        | DashToken::Series1
        | DashToken::Series2
        | DashToken::Series3
        | DashToken::Series4
        | DashToken::Series5
        | DashToken::Series6
        | DashToken::Series7
        | DashToken::Series8 => "none",
    }
}

/// The knobs. Only the canvas and the ink differ between the modes.
const fn knob(knob: Knob, mode: Mode) -> &'static str {
    match knob {
        // Dark text on white, and light text on a dark blue-grey.
        Knob::Canvas => by_mode(mode, "#ffffff", "#131722"),
        Knob::Ink => by_mode(mode, "#131722", "#d1d4dc"),
        Knob::Contrast
        | Knob::Roundness
        | Knob::Density
        | Knob::Weight
        | Knob::TextScale
        | Knob::Motion => "1",
        Knob::FillOpacity => "0.25",
    }
}

/// The built-in `color-blind` layer: blue and vermilion for up and down, from Okabe and Ito's
/// palette, which people with any of the common kinds of colour blindness can tell apart. Red and
/// green, which the base uses, look alike to the 1 in 12 men with red-green colour blindness.
///
/// It sets the colours of data, drawings and the accent, and the fills and the selected drawing
/// follow them. In dark mode the blue is lighter, at the same hue, to reach a contrast of 3 on
/// the dark greys and 4.5 under the text on the accent. It dashes the fifth to eighth series
/// lines, each differently, so lines stay apart where the hues run out (ADR 0061).
pub(super) fn color_blind() -> Layer {
    let mut layer = Layer::new("color-blind");
    let dashes = [
        (DashToken::Series5, "4 2"),
        (DashToken::Series6, "0 2"),
        (DashToken::Series7, "6 2 0 2"),
        (DashToken::Series8, "8 3 2 3"),
    ];
    for (token, text) in dashes {
        if let Ok(value) = Value::parse_for(super::Kind::Dash, text) {
            layer.set(token, value);
        }
    }
    let both = [
        (ColorToken::Down, "#d55e00"),
        // Okabe and Ito's bluish green, so drawings don't look like the blue and vermilion data.
        (ColorToken::Drawing, "#009e73"),
    ];
    let light = [
        (ColorToken::Up, "#0072b2"),
        (ColorToken::Accent, "#0072b2"),
        (ColorToken::Line, "#000000"),
        (ColorToken::Neutral, "#6f6f6f"),
    ];
    let dark = [
        (ColorToken::Up, "#3e99dc"),
        (ColorToken::Accent, "#3e99dc"),
        (ColorToken::Line, "{knob.ink}"),
        (ColorToken::Neutral, "#8c8c8c"),
    ];
    for (token, text) in both {
        if let Ok(value) = Value::parse(text) {
            layer.set(token, value);
        }
    }
    for (mode, values) in [(Mode::Light, light), (Mode::Dark, dark)] {
        for (token, text) in values {
            if let Ok(value) = Value::parse(text) {
                layer.set_for(mode, token, value);
            }
        }
    }
    layer
}
