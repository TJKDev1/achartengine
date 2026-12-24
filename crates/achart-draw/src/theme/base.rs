//! The engine's base, which gives every token a value in each mode, and the built-in
//! `color-blind` layer (ADR 0060).
//!
//! The base is a `match` over every token, so adding a token doesn't compile until it has a base
//! value. Most values are written in terms of the knobs, so setting a knob moves every token that
//! follows it. The greys are mixes from `knob.canvas` toward `knob.ink`, with amounts picked to
//! land as close to the palettes of ADR 0039 as OKLab steps allow. The tests in `theme/tests.rs`
//! check that every value parses and resolves without the layers, and the contrast ratios that
//! [`ColorToken`] promises.

use super::token_map::TokenMap;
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
pub(super) fn values(mode: Mode) -> TokenMap<Value> {
    let mut map = TokenMap::new();
    for token in Token::all() {
        if let Ok(value) = Value::parse_for(token.kind(), text(token, mode)) {
            map.insert(token, value);
        }
    }
    map
}

/// The base's colour for `token`, which is the same in both modes where it is written in terms of
/// the knobs and other tokens.
#[expect(
    clippy::too_many_lines,
    reason = "one arm for each colour, so a new colour doesn't compile without a base value"
)]
const fn color(token: ColorToken, mode: Mode) -> &'static str {
    match token {
        ColorToken::Background => "{knob.canvas}",
        ColorToken::Text => "{knob.ink}",
        // The ladder. In dark mode step n is n * 0.07 of the way to the ink. In light mode step 1
        // is 0.04 of the way, for docked panels, and step 2, for raised ones, is as far from the
        // canvas on its other side, near white (ADR 0103). Steps 3 and 4 go toward the ink again,
        // for what stands out on a raised panel.
        ColorToken::Surface1 => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, 0.04 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.07 * {knob.contrast})",
        ),
        ColorToken::Surface2 => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, -0.04 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.14 * {knob.contrast})",
        ),
        ColorToken::Surface3 => by_mode(
            mode,
            "mix({color.surface-2}, {knob.ink}, 0.06 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.21 * {knob.contrast})",
        ),
        ColorToken::Surface4 => by_mode(
            mode,
            "mix({color.surface-2}, {knob.ink}, 0.1 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.28 * {knob.contrast})",
        ),
        ColorToken::Chrome => "{color.surface-1}",
        // The surface of `Theme::RAISED_STEP`.
        ColorToken::PaletteSurface => "{color.surface-2}",
        ColorToken::Scrim => by_mode(mode, "alpha(#000000, 0.4)", "alpha(#000000, 0.6)"),
        // The palette mock's raised shadow: faint on a light canvas, deep on a dark one.
        ColorToken::Shadow => by_mode(mode, "alpha({knob.ink}, 0.16)", "alpha(#000000, 0.7)"),
        // Fainter than the divider, so the line between two panes stands apart (#875).
        ColorToken::Grid => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, 0.05 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.07 * {knob.contrast})",
        ),
        // At least 3 to 1 on the surface it's drawn on. In dark mode the ink is dim, so step 4
        // needs all of 0.55. In light mode 0.52 is the weight of the approved designs, 4 to 1.
        ColorToken::Border => by_mode(
            mode,
            "mix({surface}, {color.text}, 0.52 * {knob.contrast})",
            "mix({surface}, {color.text}, 0.55 * {knob.contrast})",
        ),
        // Between the muted text and the canvas, at 3 to 1 on every step.
        ColorToken::TextFaint => by_mode(
            mode,
            "mix({color.text-muted}, {knob.canvas}, 0.18)",
            "mix({color.text-muted}, {knob.canvas}, 0.19)",
        ),
        // 4.5 to 1 on every step.
        ColorToken::TextMuted => by_mode(
            mode,
            "mix({knob.canvas}, {knob.ink}, 0.66 * {knob.contrast})",
            "mix({knob.canvas}, {knob.ink}, 0.84 * {knob.contrast})",
        ),
        ColorToken::AxisText | ColorToken::Crosshair => "{color.text-muted}",
        // 1.2 to 1 on the surface it's drawn on, on each step of the ladder.
        ColorToken::Divider => by_mode(
            mode,
            "mix({surface}, {color.text}, 0.09)",
            "mix({surface}, {color.text}, 0.11)",
        ),
        ColorToken::HeadingRule => "{color.divider}",
        ColorToken::ListRule => "#00000000",
        ColorToken::Hover | ColorToken::Watermark => "alpha({color.text}, 0.06)",
        // A wash of ink in light mode, because a step above a docked panel is lighter than it there
        // (ADR 0103).
        ColorToken::Track => by_mode(mode, "alpha({color.text}, 0.07)", "{surface+1}"),
        ColorToken::SelectedRow => by_mode(mode, "alpha({color.text}, 0.08)", "{surface+1}"),
        ColorToken::SelectedOption => "{surface}",
        ColorToken::SelectedOptionEdge => "{color.border}",
        ColorToken::SelectedRowText
        | ColorToken::SelectedOptionText
        | ColorToken::SelectedOptionUnderline
        | ColorToken::LastPrice
        | ColorToken::PaletteText => "{color.text}",
        ColorToken::LastPriceUp | ColorToken::LastPriceDown => "{color.last-price}",
        ColorToken::Accent | ColorToken::Series1 => by_mode(mode, "#2962ff", "#5b8cff"),
        ColorToken::Focus
        | ColorToken::SelectedRowMark
        | ColorToken::DrawingSelected
        | ColorToken::HandleOutline => "{color.accent}",
        // Away from the text on the accent, so that text keeps its contrast.
        ColorToken::AccentHover => "mix({color.accent}, {color.text}, 0.15)",
        ColorToken::OnAccent | ColorToken::HandleFill => "{color.background}",
        // A blue at least 30 degrees of hue from every colourful role, and a grey, each at
        // least 0.1 in OKLab from every other colour.
        ColorToken::Live => by_mode(mode, "oklch(0.33 0.08 226)", "oklch(0.76 0.16 230)"),
        ColorToken::Paper => by_mode(mode, "oklch(0.71 0 0)", "oklch(0.52 0 0)"),
        ColorToken::CandleUpBody | ColorToken::CandleUpBorder | ColorToken::CandleUpWick => {
            "{color.up}"
        }
        ColorToken::CandleDownBody | ColorToken::CandleDownBorder | ColorToken::CandleDownWick => {
            "{color.down}"
        }
        ColorToken::Up => by_mode(mode, "#08806f", "#26a69a"),
        ColorToken::Down => by_mode(mode, "#d32f2f", "#ef5350"),
        // Moved toward the text until they reach 4.5 to 1 on steps 0 to 3. A selected row's fill
        // is a step higher, so its versions move further.
        ColorToken::UpText => by_mode(
            mode,
            "mix({color.up}, {color.text}, 0.15)",
            "mix({color.up}, {color.text}, 0.24)",
        ),
        ColorToken::DownText => by_mode(
            mode,
            "mix({color.down}, {color.text}, 0.27)",
            "mix({color.down}, {color.text}, 0.4)",
        ),
        ColorToken::SelectedRowUp => by_mode(
            mode,
            "mix({color.up-text}, {color.selected-row-text}, 0.07)",
            "mix({color.up-text}, {color.selected-row-text}, 0.32)",
        ),
        ColorToken::SelectedRowDown => by_mode(
            mode,
            "mix({color.down-text}, {color.selected-row-text}, 0.07)",
            "mix({color.down-text}, {color.selected-row-text}, 0.32)",
        ),
        ColorToken::Line => "{color.series-1}",
        // Hues at least 30 degrees apart, each at the lightness that reaches 3 to 1 on steps 0
        // to 3.
        ColorToken::Series2 => by_mode(mode, "oklch(0.58 0.16 55)", "oklch(0.67 0.16 55)"),
        ColorToken::Series3 => by_mode(mode, "oklch(0.56 0.12 160)", "oklch(0.64 0.12 160)"),
        ColorToken::Series4 => by_mode(mode, "oklch(0.59 0.16 305)", "oklch(0.68 0.16 305)"),
        ColorToken::Series5 => by_mode(mode, "oklch(0.57 0.14 90)", "oklch(0.66 0.14 90)"),
        ColorToken::Series6 => by_mode(mode, "oklch(0.59 0.16 350)", "oklch(0.68 0.16 350)"),
        ColorToken::Series7 => by_mode(mode, "oklch(0.56 0.15 125)", "oklch(0.65 0.15 125)"),
        // A cyan for the eighth series and for notes, clear of the live mark's blue.
        ColorToken::Series8 | ColorToken::Info => {
            by_mode(mode, "oklch(0.56 0.12 195)", "oklch(0.65 0.12 195)")
        }
        ColorToken::Warning => by_mode(mode, "oklch(0.57 0.15 75)", "oklch(0.66 0.15 75)"),
        ColorToken::Danger => by_mode(mode, "oklch(0.59 0.19 25)", "oklch(0.68 0.19 25)"),
        ColorToken::Neutral => by_mode(mode, "#667780", "#8a9ba5"),
        ColorToken::VolumeUp | ColorToken::VolumeDown => "{color.neutral}",
        // In light mode a dark amber, as the dark mode's orange has a contrast of 2.2 on white,
        // and redder oranges look like the down colour.
        ColorToken::Drawing => by_mode(mode, "#b26a00", "#ff9800"),
        ColorToken::UpFill => "alpha({color.up}, {knob.fill-opacity})",
        ColorToken::DownFill => "alpha({color.down}, {knob.fill-opacity})",
        ColorToken::AreaFill => "alpha({color.line}, {knob.fill-opacity})",
        // Nothing is drawn behind neutral areas such as a volume profile, so they take twice the
        // opacity of the other fills.
        ColorToken::NeutralFill => "alpha({color.neutral}, 2 * {knob.fill-opacity})",
        // References `color.selected-row` (not `{surface+1}` directly) so overriding
        // `color.selected-row` propagates to the palette (ADR 0075).
        ColorToken::PaletteSelectedRow => "{color.selected-row}",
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
        // At 1.5 an icon's lines would round to 2 device pixels at scales 1 and 1.25, too heavy for
        // a drawing 16 pixels wide.
        LengthToken::ThinLineWidth | LengthToken::IconLineWidth => "1 * {knob.weight}",
        // A theme with hairlines shouldn't thin the focus ring or a selected row's mark, so
        // they don't follow the knob.
        LengthToken::FocusWidth | LengthToken::SelectedRowMarkWidth => "2",
        LengthToken::SelectedOptionUnderlineWidth | LengthToken::HeadingRuleWidth => "0",
        LengthToken::TextXs => "10 * {knob.text-scale}",
        LengthToken::TextSm => "11 * {knob.text-scale}",
        LengthToken::TextMd => "12 * {knob.text-scale}",
        LengthToken::TextLg => "14 * {knob.text-scale}",
        // Icons sit beside text, so they grow with it, and their lines follow the other lines.
        LengthToken::TextXl | LengthToken::IconSize => "16 * {knob.text-scale}",
        // A denser theme packs controls closer, so they shrink with the spaces between them.
        LengthToken::ControlHeight => "28 * {knob.density}",
        LengthToken::SmallSpace => "4 * {knob.density}",
        LengthToken::MediumSpace => "8 * {knob.density}",
        LengthToken::LargeSpace => "16 * {knob.density}",
        LengthToken::SmallRadius => "2 * {knob.roundness}",
        LengthToken::MediumRadius => "4 * {knob.roundness}",
        LengthToken::LargeRadius => "8 * {knob.roundness}",
        LengthToken::PaletteRadius => "{radius.large}",
        LengthToken::PaletteWidth => "560",
        LengthToken::PaletteRowHeight => "2 * {size.text-md}",
        LengthToken::ShadowOffset => "12",
        LengthToken::ShadowBlur => "32",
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
        WeightToken::Label => "500",
        WeightToken::Strong => "600",
        WeightToken::Selected => "{weight.strong}",
    }
}

/// The dashes, the same in both modes. The crosshair's lines are dashed, so that they don't read as
/// lines of the chart.
const fn dash(token: DashToken) -> &'static str {
    match token {
        DashToken::Crosshair => "4 4",
        DashToken::Grid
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
/// follow them. The eight series colours are the palette's blue, orange, bluish green,
/// vermilion, sky blue, reddish purple and yellow, then the ink in place of its black. Each keeps
/// its hue but is darkened in light mode, and lightened in dark mode where needed, to reach 3 to 1
/// on steps 0 to 3. The lighter dark-mode blue also keeps the text on the accent at 4.5 to 1. The
/// fifth to eighth series lines are dashed, each differently, because the sky blue lies close to
/// the blue (ADR 0061).
pub(super) fn color_blind() -> Layer {
    const DASHES: [(DashToken, &str); 4] = [
        (DashToken::Series5, "4 2"),
        (DashToken::Series6, "0 2"),
        (DashToken::Series7, "6 2 0 2"),
        (DashToken::Series8, "8 3 2 3"),
    ];
    const BOTH: [(ColorToken, &str); 4] = [
        (ColorToken::Down, "{color.series-4}"),
        // The bluish green, so drawings don't look like the blue and vermilion data.
        (ColorToken::Drawing, "{color.series-3}"),
        (ColorToken::Series8, "{knob.ink}"),
        (ColorToken::Info, "{color.series-5}"),
    ];
    const LIGHT: [(ColorToken, &str); 11] = [
        // The live mark moves to a cyan, as the palette's blues take the hues around the base's.
        (ColorToken::Live, "oklch(0.33 0.08 198)"),
        (ColorToken::Up, "#0072b2"),
        (ColorToken::Accent, "#0072b2"),
        (ColorToken::Neutral, "#6f6f6f"),
        (ColorToken::Series1, "#0072b2"),
        (ColorToken::Series2, "#9e6c00"),
        (ColorToken::Series3, "#008661"),
        (ColorToken::Series4, "#c25500"),
        (ColorToken::Series5, "#0e7eb0"),
        (ColorToken::Series6, "#ab5b89"),
        (ColorToken::Series7, "#827a00"),
    ];
    const DARK: [(ColorToken, &str); 11] = [
        (ColorToken::Live, "oklch(0.82 0.14 198)"),
        (ColorToken::Up, "#3e99dc"),
        (ColorToken::Accent, "#3e99dc"),
        (ColorToken::Neutral, "#8c8c8c"),
        (ColorToken::Series1, "#3e99dc"),
        (ColorToken::Series2, "#e69f00"),
        (ColorToken::Series3, "#16a479"),
        (ColorToken::Series4, "#ea7126"),
        (ColorToken::Series5, "#56b4e9"),
        (ColorToken::Series6, "#cc79a7"),
        (ColorToken::Series7, "#f0e442"),
    ];
    let mut layer = Layer::new("color-blind");
    layer.trusted = true;
    for &(token, text) in &DASHES {
        if let Ok(value) = Value::parse_for(super::Kind::Dash, text) {
            layer.set(Token::Dash(token), value);
        }
    }
    for &(token, text) in &BOTH {
        if let Ok(value) = Value::parse(text) {
            layer.set(Token::Color(token), value);
        }
    }
    for (mode, values) in [(Mode::Light, &LIGHT[..]), (Mode::Dark, &DARK[..])] {
        for &(token, text) in values {
            if let Ok(value) = Value::parse(text) {
                layer.set_for(mode, Token::Color(token), value);
            }
        }
    }
    layer
}
