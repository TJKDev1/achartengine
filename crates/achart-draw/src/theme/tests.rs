#![expect(clippy::float_cmp, reason = "the lengths compared are exact in f32")]

use super::contrast::{Pair, below_minimum, contrast, over, pairs};
use super::{
    BuiltIn, ColorToken, DashToken, FontToken, Kind, Knob, Layer, LengthToken, Mode, MotionToken,
    Origin, Reason, Resolved, Source, Theme, Token, Value, Warning, WeightToken, base,
};
use crate::{Color, Length, Paint};
use alloc::borrow::ToOwned;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

mod commands;
mod file;
mod ink;
mod marks;
mod surface;
mod typed;

/// A layer called `name` with each token set to its value in both modes.
fn layer(name: &str, values: &[(Token, &str)]) -> Layer {
    let mut layer = Layer::new(name);
    for (token, text) in values {
        layer.set(*token, Value::parse_for(token.kind(), text).unwrap());
    }
    layer
}

/// The base in `mode` with `layers` on it.
fn theme(mode: Mode, layers: Vec<Layer>) -> Theme {
    Theme::from_layers(mode, layers)
}

const UP: Token = Token::Color(ColorToken::Up);
const DOWN: Token = Token::Color(ColorToken::Down);
const LINE_WIDTH: Token = Token::Length(LengthToken::LineWidth);

fn hex(rgb: u32) -> Color {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color::rgb(r, g, b)
}

#[test]
fn a_ratio_of_exactly_the_minimum_meets_it() {
    assert!(!below_minimum(4.5, 4.5), "equal");
    assert!(below_minimum(4.499, 4.5), "just under");
    assert!(!below_minimum(4.501, 4.5), "just over");
}

#[test]
fn contrast_matches_wcag_examples() {
    let black = Color::rgb(0, 0, 0);
    let white = Color::rgb(255, 255, 255);
    let cases = [
        (black, white, 21.0, "black on white"),
        (white, white, 1.0, "a colour on itself"),
        (hex(0x76_76_76), white, 4.54, "the lightest grey AA allows"),
        (hex(0x77_77_77), white, 4.48, "one step lighter fails"),
        (hex(0x00_00_ff), white, 8.59, "blue"),
        (
            hex(0x04_04_04),
            black,
            1.02,
            "the dark end of the sRGB curve",
        ),
    ];
    for (a, b, ratio, case) in cases {
        let measured = contrast(a, b);
        assert!((measured - ratio).abs() < 0.01, "{case}: {measured}");
        assert!(
            (contrast(b, a) - measured).abs() < 1e-12,
            "{case}: the order doesn't matter"
        );
    }
}

/// Each built-in theme in each mode it has, and the color-blind layer in dark mode too, which the
/// `color-blind` built-in only shows in light mode.
fn every_built_in() -> Vec<(String, Theme)> {
    let mut themes = Vec::new();
    for built_in in BuiltIn::ALL {
        for mode in Mode::ALL {
            let theme = built_in.theme(mode);
            if theme.mode() == mode {
                themes.push((built_in.name().to_owned(), theme));
            }
        }
    }
    themes.push((
        "the color-blind layer".to_owned(),
        theme(Mode::Dark, vec![Layer::color_blind()]),
    ));
    themes
}

/// Text needs 4.5 to 1 against what it's drawn on (WCAG 1.4.3), and the marks of data,
/// drawings and controls need 3 to 1 (WCAG 1.4.11).
#[test]
fn every_built_in_theme_meets_wcag_aa() {
    for (name, theme) in every_built_in() {
        let mode = theme.mode();
        assert_eq!(theme.warnings(), [], "{name} in {mode}");
        for Pair {
            front,
            back,
            step,
            minimum,
        } in pairs(theme.raised_step(1))
        {
            let front_color = theme.paint(Paint::Raised(front, step), 0);
            let back_color = theme.paint(Paint::Raised(back, step), 0);
            assert_eq!(front_color.a, 255, "{name} in {mode}: {front:?} is opaque");
            let fill = theme.color(ColorToken::surface(step));
            let ratio = contrast(front_color, over(back_color, fill));
            assert!(
                ratio >= minimum,
                "{name} in {mode}: {front:?} on {back:?} on step {step} has contrast {ratio:.2}"
            );
        }
    }
    assert_eq!(
        pairs(1).len(),
        171,
        "6 colours on steps 0 to 4, 31 on steps 0 to 3, 6 on steps 0 and 1, 2 on the chrome, and 3 on the palette"
    );
}

#[test]
fn text_needs_4_5_and_marks_3() {
    let text = [
        ColorToken::Text,
        ColorToken::TextMuted,
        ColorToken::AxisText,
        ColorToken::UpText,
        ColorToken::DownText,
        ColorToken::SelectedRowText,
        ColorToken::SelectedRowUp,
        ColorToken::SelectedRowDown,
        ColorToken::SelectedOptionText,
        ColorToken::OnAccent,
        ColorToken::PaletteText,
    ];
    for pair in pairs(1) {
        let minimum = if text.contains(&pair.front) {
            4.5
        } else if pair.front == ColorToken::Divider {
            1.2
        } else {
            3.0
        };
        assert_eq!(pair.minimum, minimum, "{pair:?}");
    }
}

#[test]
fn low_contrast_is_a_warning() {
    let grey = layer("grey", &[(Token::Color(ColorToken::Text), "#ababab")]);
    let theme = theme(Mode::Light, vec![grey]);
    let warnings: Vec<_> = theme
        .warnings()
        .iter()
        .filter_map(|warning| {
            let Warning::LowContrast {
                front,
                back,
                step,
                ratio,
                minimum,
            } = warning
            else {
                return None;
            };
            Some((
                *front,
                *back,
                *step,
                (ratio * 100.0).round() / 100.0,
                *minimum,
            ))
        })
        .filter(|(front, ..)| *front == ColorToken::Text)
        .take(3)
        .collect();
    assert_eq!(
        warnings,
        [
            (ColorToken::Text, ColorToken::Background, 0, 2.3, 4.5),
            (ColorToken::Text, ColorToken::Surface1, 1, 2.09, 4.5),
            (ColorToken::Text, ColorToken::Surface2, 2, 2.3, 4.5),
        ],
        "grey text on white and the surfaces"
    );
}

#[test]
fn a_pair_the_same_on_every_step_is_warned_about_once() {
    let pale = layer("pale", &[(Token::Color(ColorToken::OnAccent), "#3060ff")]);
    let warned: Vec<_> = theme(Mode::Light, vec![pale])
        .warnings()
        .iter()
        .filter(|warning| {
            matches!(
                warning,
                Warning::LowContrast {
                    front: ColorToken::OnAccent,
                    back: ColorToken::Accent,
                    ..
                }
            )
        })
        .cloned()
        .collect();
    assert_eq!(warned.len(), 1, "{warned:?}");
}

#[test]
fn see_through_colours_are_laid_over_what_is_behind_them() {
    // Half-transparent black text over white reads as a mid grey.
    let faint = layer("faint", &[(Token::Color(ColorToken::Text), "#00000080")]);
    let theme = theme(Mode::Light, vec![faint]);
    let ratio = theme
        .warnings()
        .iter()
        .find_map(|warning| {
            let Warning::LowContrast {
                front: ColorToken::Text,
                back: ColorToken::Background,
                ratio,
                ..
            } = warning
            else {
                return None;
            };
            Some(*ratio)
        })
        .unwrap();
    let grey = Color::rgb(127, 127, 127);
    assert!(
        (ratio - contrast(grey, Color::rgb(255, 255, 255))).abs() < 1e-9,
        "{ratio}"
    );
    // A see-through surface is laid over the background, so text on it passes, and it can't be
    // told apart from the background.
    let glass = layer(
        "glass",
        &[(Token::Color(ColorToken::Surface1), "#00000000")],
    );
    assert_eq!(
        Theme::from_layers(Mode::Dark, vec![glass]).warnings(),
        [Warning::FlatLadder { step: 1 }],
        "a clear surface shows the background"
    );
}

#[test]
fn the_base_parses_and_resolves_alone() {
    for mode in Mode::ALL {
        for token in Token::all() {
            let text = base::text(token, mode);
            assert!(
                Value::parse_for(token.kind(), text).is_ok(),
                "{mode} {token:?}: {text}"
            );
            assert!(!text.contains("below("), "{mode} {token:?}: {text}");
        }
        let base = Theme::new(mode);
        assert_eq!(base.warnings(), [], "{mode}");
        for token in Token::all() {
            assert_eq!(base.source(token).origin, Origin::Base, "{mode} {token:?}");
        }
    }
}

#[test]
fn the_divider_stands_out_from_the_grid_in_every_built_in_theme() {
    for (name, theme) in every_built_in() {
        let on_background = |token| {
            let background = theme.color(ColorToken::Background);
            contrast(theme.color(token), background) - 1.0
        };
        let (grid, divider) = (
            on_background(ColorToken::Grid),
            on_background(ColorToken::Divider),
        );
        let mode = theme.mode();
        assert!(grid > 0.07, "{name} in {mode}: the grid shows: {grid:.3}");
        assert!(
            divider > 1.5 * grid,
            "{name} in {mode}: {divider:.3} against {grid:.3}"
        );
    }
}

#[test]
fn the_greys_land_near_the_old_palettes() {
    // ADR 0039's surface. The border and muted text are darker in light mode and lighter in
    // dark, to reach their contrast on every step of the ladder (ADR 0061), and the grid is
    // fainter, to stand back from the divider (#875).
    let old = [(Mode::Light, [0xf3_f4_f6]), (Mode::Dark, [0x1e_22_2d])];
    let greys = [ColorToken::Surface1];
    for (mode, colors) in old {
        let theme = Theme::new(mode);
        for (token, old) in greys.into_iter().zip(colors) {
            let now = theme.color(token).to_oklab();
            let old = hex(old).to_oklab();
            let distance = libm::hypot(
                libm::hypot(now.lightness - old.lightness, now.a - old.a),
                now.b - old.b,
            );
            assert!(distance < 0.01, "{mode} {token:?}: {distance}");
        }
        assert_eq!(
            theme.color(ColorToken::Crosshair),
            theme.color(ColorToken::TextMuted),
            "{mode}: the crosshair is muted text"
        );
    }
}

#[test]
fn the_base_keeps_the_old_colours() {
    let light = Theme::new(Mode::Light);
    let dark = Theme::new(Mode::Dark);
    let cases = [
        (ColorToken::Background, 0xff_ff_ff, 0x13_17_22),
        (ColorToken::Text, 0x13_17_22, 0xd1_d4_dc),
        (ColorToken::Accent, 0x29_62_ff, 0x5b_8c_ff),
        (ColorToken::OnAccent, 0xff_ff_ff, 0x13_17_22),
        (ColorToken::Up, 0x08_80_6f, 0x26_a6_9a),
        (ColorToken::Down, 0xd3_2f_2f, 0xef_53_50),
        (ColorToken::Line, 0x29_62_ff, 0x5b_8c_ff),
        (ColorToken::Neutral, 0x66_77_80, 0x8a_9b_a5),
        (ColorToken::Drawing, 0xb2_6a_00, 0xff_98_00),
        (ColorToken::DrawingSelected, 0x29_62_ff, 0x5b_8c_ff),
        (ColorToken::HandleFill, 0xff_ff_ff, 0x13_17_22),
        (ColorToken::HandleOutline, 0x29_62_ff, 0x5b_8c_ff),
    ];
    for (token, in_light, in_dark) in cases {
        assert_eq!(light.color(token), hex(in_light), "light {token:?}");
        assert_eq!(dark.color(token), hex(in_dark), "dark {token:?}");
    }
    let fill = Color {
        a: 64,
        ..hex(0x26_a6_9a)
    };
    assert_eq!(dark.color(ColorToken::UpFill), fill, "a quarter opacity");
    let neutral = Color {
        a: 128,
        ..hex(0x8a_9b_a5)
    };
    assert_eq!(dark.color(ColorToken::NeutralFill), neutral, "half");
}

#[test]
fn the_color_blind_layer_avoids_red_and_green_for_up_and_down() {
    let light = theme(Mode::Light, vec![Layer::color_blind()]);
    let cases = [
        (ColorToken::Up, 0x00_72_b2, "blue"),
        (ColorToken::Accent, 0x00_72_b2, "the accent is the blue"),
        (ColorToken::Down, 0xc2_55_00, "vermilion"),
        (ColorToken::Series4, 0xc2_55_00, "the series' vermilion"),
        (ColorToken::Line, 0x00_72_b2, "the first series' blue"),
        (ColorToken::Neutral, 0x6f_6f_6f, "grey"),
        (ColorToken::Drawing, 0x00_86_61, "bluish green"),
        (ColorToken::Series3, 0x00_86_61, "the series' bluish green"),
        (ColorToken::Series8, 0x13_17_22, "the ink"),
        (
            ColorToken::HandleOutline,
            0x00_72_b2,
            "handles follow the accent",
        ),
        (ColorToken::Background, 0xff_ff_ff, "the base's background"),
    ];
    for (token, rgb, case) in cases {
        assert_eq!(light.color(token), hex(rgb), "{case}");
    }
    let dark = theme(Mode::Dark, vec![Layer::color_blind()]);
    let up = dark.color(ColorToken::Up).to_oklch();
    let blue = hex(0x00_72_b2).to_oklch();
    assert!((up.hue - blue.hue).abs() < 1.0, "the same hue: {}", up.hue);
    assert!(up.lightness > blue.lightness, "lighter: {}", up.lightness);
    assert_eq!(dark.color(ColorToken::Line), hex(0x3e_99_dc), "the blue");
    assert_eq!(dark.color(ColorToken::Series8), hex(0xd1_d4_dc), "the ink");
    assert_eq!(dark.color(ColorToken::Down), hex(0xea_71_26), "vermilion");
    assert_eq!(Layer::color_blind().name, "color-blind", "the layer's name");
}

#[test]
fn drawings_differ_from_the_data() {
    for (name, theme) in every_built_in() {
        let mode = theme.mode();
        let drawing = theme.color(ColorToken::Drawing);
        for token in [ColorToken::Up, ColorToken::Down, ColorToken::Line] {
            assert_ne!(drawing, theme.color(token), "{name} in {mode}: {token:?}");
        }
        assert_ne!(
            drawing,
            theme.color(ColorToken::DrawingSelected),
            "{name} in {mode}: a selected drawing changes colour"
        );
    }
}

#[test]
fn fills_are_see_through_versions_of_their_colours() {
    let fills = [
        (ColorToken::UpFill, ColorToken::Up),
        (ColorToken::DownFill, ColorToken::Down),
        (ColorToken::AreaFill, ColorToken::Line),
        (ColorToken::NeutralFill, ColorToken::Neutral),
    ];
    for (name, theme) in every_built_in() {
        for (fill, of) in fills {
            let (fill_color, color) = (theme.color(fill), theme.color(of));
            assert_eq!(
                Color {
                    a: 255,
                    ..fill_color
                },
                color,
                "{name}: {fill:?} has the colour of {of:?}"
            );
            assert!(fill_color.a < 255, "{name}: {fill:?} is see-through");
        }
    }
}

#[test]
fn every_token_comes_once_in_order() {
    let all: Vec<Token> = Token::all().collect();
    // Strictly increasing, so each token comes once and in the order its kind's array lists it.
    assert!(all.is_sorted_by(|a, b| a < b), "{all:?}");
    let kinds = [
        ColorToken::ALL.map(Token::Color).to_vec(),
        LengthToken::ALL.map(Token::Length).to_vec(),
        MotionToken::ALL.map(Token::Motion).to_vec(),
        Knob::ALL.map(Token::Knob).to_vec(),
        FontToken::ALL.map(Token::Font).to_vec(),
        WeightToken::ALL.map(Token::Weight).to_vec(),
        DashToken::ALL.map(Token::Dash).to_vec(),
    ];
    assert_eq!(all, kinds.concat());
    for (index, token) in all.into_iter().enumerate() {
        assert_eq!(token.index(), index, "{token:?}");
    }
}

#[test]
fn names_find_their_tokens() {
    let mut names = Vec::new();
    for token in Token::all() {
        assert_eq!(Token::from_name(token.name()), Some(token), "{token:?}");
        names.push(token.name());
    }
    for token in Token::all() {
        let (kind, prefix) = match token {
            Token::Knob(knob) => {
                assert_eq!(Knob::from_name(knob.name()), Some(knob), "{knob:?}");
                (knob.kind(), "knob.")
            }
            Token::Color(color) => {
                assert_eq!(ColorToken::from_name(color.name()), Some(color));
                (Kind::Color, "color.")
            }
            Token::Length(length) => {
                assert_eq!(LengthToken::from_name(length.name()), Some(length));
                (Kind::Length, "")
            }
            Token::Motion(motion) => {
                assert_eq!(MotionToken::from_name(motion.name()), Some(motion));
                (Kind::Duration, "motion.")
            }
            Token::Font(font) => (Kind::Font, font.name()),
            Token::Weight(weight) => (Kind::Weight, weight.name()),
            Token::Dash(dash) => (Kind::Dash, dash.name()),
        };
        assert_eq!(token.kind(), kind, "{token:?}");
        assert!(token.name().starts_with(prefix), "{token:?}");
    }
    let count = names.len();
    assert_eq!(
        count, 131,
        "75 colours, 26 lengths, 3 durations, 9 knobs, 3 fonts, 4 weights and 11 dashes"
    );
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count, "names are unique");
    assert_eq!(Token::from_name("color.nope"), None, "unknown token");
    assert_eq!(Knob::from_name("color.up"), None, "a colour isn't a knob");
    assert_eq!(
        [Knob::Canvas, Knob::Ink, Knob::Contrast].map(Knob::kind),
        [Kind::Color, Kind::Color, Kind::Number],
        "knob kinds"
    );
    for built_in in BuiltIn::ALL {
        assert_eq!(BuiltIn::from_name(built_in.name()), Some(built_in));
        assert_eq!(built_in.to_string(), built_in.name());
    }
    assert_eq!(BuiltIn::from_name("sepia"), None, "unknown theme");
    assert_eq!(Mode::Light.to_string(), "light", "mode name");
    assert_eq!(Mode::default(), Mode::Dark, "dark is the default");
}

fn knob_scale(token: LengthToken) -> f32 {
    match token {
        LengthToken::LineWidth
        | LengthToken::ThinLineWidth
        | LengthToken::DrawingWidth
        | LengthToken::IconLineWidth => 0.5,
        LengthToken::FocusWidth
        | LengthToken::SelectedRowMarkWidth
        | LengthToken::SelectedOptionUnderlineWidth
        | LengthToken::HeadingRuleWidth
        | LengthToken::PaletteWidth
        | LengthToken::ShadowOffset
        | LengthToken::ShadowBlur => 1.0,
        LengthToken::TextXs
        | LengthToken::TextSm
        | LengthToken::TextMd
        | LengthToken::TextLg
        | LengthToken::TextXl
        | LengthToken::IconSize
        | LengthToken::PaletteRowHeight => 1.5,
        LengthToken::SmallSpace
        | LengthToken::MediumSpace
        | LengthToken::LargeSpace
        | LengthToken::ControlHeight => 0.75,
        LengthToken::SmallRadius
        | LengthToken::MediumRadius
        | LengthToken::LargeRadius
        | LengthToken::PaletteRadius => 3.0,
    }
}

#[test]
fn lengths_follow_their_knobs() {
    let theme = Theme::new(Mode::Light);
    let lengths = [
        (LengthToken::LineWidth, 2.0),
        (LengthToken::ThinLineWidth, 1.0),
        (LengthToken::FocusWidth, 2.0),
        (LengthToken::DrawingWidth, 2.0),
        (LengthToken::SelectedRowMarkWidth, 2.0),
        (LengthToken::SelectedOptionUnderlineWidth, 0.0),
        (LengthToken::HeadingRuleWidth, 0.0),
        (LengthToken::IconLineWidth, 1.0),
        (LengthToken::TextXs, 10.0),
        (LengthToken::TextSm, 11.0),
        (LengthToken::TextMd, 12.0),
        (LengthToken::TextLg, 14.0),
        (LengthToken::TextXl, 16.0),
        (LengthToken::IconSize, 16.0),
        (LengthToken::ControlHeight, 28.0),
        (LengthToken::SmallSpace, 4.0),
        (LengthToken::MediumSpace, 8.0),
        (LengthToken::LargeSpace, 16.0),
        (LengthToken::SmallRadius, 2.0),
        (LengthToken::MediumRadius, 4.0),
        (LengthToken::LargeRadius, 8.0),
        (LengthToken::PaletteRadius, 8.0),
        (LengthToken::PaletteWidth, 560.0),
        (LengthToken::PaletteRowHeight, 24.0),
        (LengthToken::ShadowOffset, 12.0),
        (LengthToken::ShadowBlur, 32.0),
    ];
    let knobs = layer(
        "knobs",
        &[
            (Token::Knob(Knob::Weight), "0.5"),
            (Token::Knob(Knob::TextScale), "1.5"),
            (Token::Knob(Knob::Density), "0.75"),
            (Token::Knob(Knob::Roundness), "3"),
        ],
    );
    let turned = theme.with(knobs);
    for (token, pixels) in lengths {
        assert_eq!(theme.length(token), pixels, "{token:?}");
        assert_eq!(
            turned.length(token),
            pixels * knob_scale(token),
            "{token:?} turned"
        );
    }
    assert_eq!(
        turned.resolved(Token::Knob(Knob::Roundness)),
        Resolved::Number(3.0),
        "a knob reads as a number"
    );
}

#[test]
fn durations_follow_their_knob() {
    let theme = Theme::new(Mode::Light);
    let turned = theme.with(layer("slow", &[(Token::Knob(Knob::Motion), "0.5")]));
    let motions = [
        (MotionToken::Fast, 100),
        (MotionToken::Normal, 200),
        (MotionToken::Slow, 300),
    ];
    for (token, millis) in motions {
        assert_eq!(theme.motion(token), millis, "{token:?}");
        assert_eq!(turned.motion(token), millis / 2, "{token:?} turned");
    }
}

#[test]
fn the_reduced_motion_layer_stops_every_duration_the_layers_below_set() {
    let slow = layer(
        "slow",
        &[
            (Token::Knob(Knob::Motion), "2"),
            (Token::Motion(MotionToken::Fast), "50"),
        ],
    );
    let still = Layer::reduced_motion();
    assert_eq!(still.name, "Reduced motion", "its name");
    let theme = theme(Mode::Dark, vec![slow, still]);
    for token in MotionToken::ALL {
        assert_eq!(theme.motion(token), 0, "{token:?}");
    }
    assert!(theme.warnings().is_empty(), "{:?}", theme.warnings());
}

#[test]
fn colours_follow_their_knobs() {
    let warm = layer(
        "warm",
        &[
            (Token::Knob(Knob::Canvas), "#f5f2ec"),
            (Token::Knob(Knob::Ink), "#2a2620"),
            (Token::Knob(Knob::FillOpacity), "0.5"),
        ],
    );
    let theme = theme(Mode::Light, vec![warm]);
    assert_eq!(
        theme.color(ColorToken::Background),
        hex(0xf5_f2_ec),
        "canvas"
    );
    assert_eq!(theme.color(ColorToken::Text), hex(0x2a_26_20), "ink");
    assert_eq!(
        theme.color(ColorToken::HandleFill),
        hex(0xf5_f2_ec),
        "handle"
    );
    let surface = theme.color(ColorToken::Surface1).to_oklch();
    assert!(
        surface.hue > 60.0 && surface.hue < 90.0 && surface.chroma > 0.005,
        "a warm canvas gives warm greys: {surface:?}"
    );
    assert_eq!(theme.color(ColorToken::UpFill).a, 128, "fill opacity");
    assert_eq!(theme.color(ColorToken::NeutralFill).a, 255, "twice that");

    let flat = layer("flat", &[(Token::Knob(Knob::Contrast), "0")]);
    let flat = Theme::new(Mode::Dark).with(flat);
    for token in [ColorToken::Surface1, ColorToken::Border, ColorToken::Grid] {
        assert_eq!(
            flat.color(token),
            flat.color(ColorToken::Background),
            "no contrast: {token:?}"
        );
    }
    let strong =
        Theme::new(Mode::Dark).with(layer("strong", &[(Token::Knob(Knob::Contrast), "9")]));
    assert_eq!(
        strong.color(ColorToken::TextMuted),
        strong.color(ColorToken::Text),
        "a step past the ink stops at the ink"
    );
}

#[test]
fn the_topmost_layer_wins_and_a_mode_beats_both() {
    let mut lower = layer("lower", &[(UP, "#000001"), (DOWN, "#000002")]);
    lower.set_for(Mode::Dark, DOWN, Value::parse("#000003").unwrap());
    let mut upper = layer("upper", &[(UP, "#000004")]);
    upper.set_for(Mode::Light, UP, Value::parse("#000005").unwrap());
    let dark = theme(Mode::Dark, vec![lower.clone(), upper.clone()]);
    assert_eq!(dark.color(ColorToken::Up), hex(4), "the upper layer");
    assert_eq!(
        dark.color(ColorToken::Down),
        hex(3),
        "the lower's dark value"
    );
    let mut light = dark.clone();
    light.set_mode(Mode::Light);
    assert_eq!(light.mode(), Mode::Light, "mode");
    assert_eq!(
        light.color(ColorToken::Up),
        hex(5),
        "the upper's light value"
    );
    assert_eq!(
        light.color(ColorToken::Down),
        hex(2),
        "the lower's value for both"
    );
    assert_eq!(
        light.source(UP),
        Source {
            origin: Origin::Layer {
                index: 1,
                mode: Some(Mode::Light)
            },
            value: Value::parse("#000005").unwrap(),
        },
        "the source of the light up"
    );
    assert_eq!(
        light.source(DOWN).origin,
        Origin::Layer {
            index: 0,
            mode: None
        },
        "the source of the light down"
    );
    assert_eq!(light.layers(), [lower, upper], "the layers");
}

#[test]
fn the_source_of_a_base_value_is_as_written() {
    let theme = Theme::default();
    assert_eq!(theme.mode(), Mode::Dark, "the default is dark");
    let source = theme.source(Token::Color(ColorToken::Grid));
    assert_eq!(source.origin, Origin::Base, "origin");
    assert_eq!(
        source.value.to_string(),
        "mix({knob.canvas}, {knob.ink}, 0.07 * {knob.contrast})",
        "value"
    );
    let source = Theme::new(Mode::Light).source(Token::Knob(Knob::Canvas));
    assert_eq!(source.value.to_string(), "#ffffff", "the light canvas");
}

#[test]
fn references_follow_the_whole_stack() {
    let user = layer("user", &[(UP, "#0000ff")]);
    let theme = Theme::new(Mode::Dark).with(user);
    assert_eq!(
        theme.color(ColorToken::UpFill),
        Color { a: 64, ..hex(0xff) },
        "the base's fill follows the user's colour"
    );
}

#[test]
fn below_swaps_what_lies_underneath() {
    let theme_layer = layer("theme", &[(UP, "#00ff00"), (DOWN, "#ff0000")]);
    let red_up = layer(
        "red up",
        &[(UP, "below({color.down})"), (DOWN, "below({color.up})")],
    );
    let theme = theme(Mode::Dark, vec![theme_layer, red_up.clone()]);
    assert_eq!(theme.color(ColorToken::Up), hex(0xff_00_00), "up");
    assert_eq!(theme.color(ColorToken::Down), hex(0x00_ff_00), "down");
    assert_eq!(
        theme.color(ColorToken::UpFill),
        Color {
            a: 64,
            ..hex(0xff_00_00)
        },
        "the fill follows the swapped colour"
    );
    assert_eq!(dropped(&theme), [], "no cycle");
    let alone = Theme::new(Mode::Light).with(red_up);
    assert_eq!(alone.color(ColorToken::Up), hex(0xd3_2f_2f), "on the base");
}

#[test]
fn below_resolves_references_on_the_shorter_stack() {
    let lower = layer("lower", &[(UP, "#0000ff")]);
    let upper = layer(
        "upper",
        &[(DOWN, "below({color.up-fill})"), (UP, "#00ff00")],
    );
    let theme = theme(Mode::Dark, vec![lower, upper]);
    assert_eq!(
        theme.color(ColorToken::Down),
        Color { a: 64, ..hex(0xff) },
        "the fill as the lower layer made it"
    );
}

/// The warnings that dropped values give, without the contrast ones.
fn dropped(theme: &Theme) -> Vec<Warning> {
    theme
        .warnings()
        .iter()
        .filter(|warning| matches!(warning, Warning::Dropped { .. }))
        .cloned()
        .collect()
}

fn dropped_warning(layer: usize, mode: Option<Mode>, token: Token, reason: Reason) -> Warning {
    Warning::Dropped {
        layer,
        mode,
        token,
        reason,
    }
}

#[test]
fn a_value_that_does_not_resolve_gives_way_to_the_next_one_down() {
    let cases = [
        (
            "{color.nope}",
            Reason::UnknownToken("color.nope".to_owned()),
        ),
        ("{width.line}", Reason::WrongKind),
        ("#000000 * 2", Reason::WrongKind),
        ("mix(#000000, 1, 0.5)", Reason::WrongKind),
        ("mix(#000000, #ffffff, #000000)", Reason::WrongKind),
        ("alpha(1, 0.5)", Reason::WrongKind),
        ("lighten(#000000)", Reason::BadCall("lighten".to_owned())),
        ("mix(#000000, #ffffff)", Reason::BadCall("mix".to_owned())),
        (
            "mix(#000000, #ffffff, 1e300 * 1e300 * 0)",
            Reason::NotFinite,
        ),
    ];
    for (text, reason) in cases {
        let mut layer = layer("lower", &[(UP, "#0000ff")]);
        layer.set_for(Mode::Light, UP, Value::parse(text).unwrap());
        let theme = theme(Mode::Light, vec![layer]);
        assert_eq!(
            theme.color(ColorToken::Up),
            hex(0xff),
            "{text}: the value for both"
        );
        assert_eq!(
            dropped(&theme),
            [dropped_warning(0, Some(Mode::Light), UP, reason)],
            "{text}"
        );
    }
}

#[test]
fn a_length_that_does_not_resolve_gives_way_to_the_base() {
    let lengths = [
        ("#000000", Reason::WrongKind),
        ("{motion.fast}", Reason::WrongKind),
        ("1e300 * 1e300", Reason::NotFinite),
        ("{width.thin} * {width.thin}", Reason::WrongKind),
    ];
    for (text, reason) in lengths {
        let theme = Theme::new(Mode::Light).with(layer("user", &[(LINE_WIDTH, text)]));
        assert_eq!(
            theme.length(LengthToken::LineWidth),
            2.0,
            "{text}: the base's"
        );
        assert_eq!(
            dropped(&theme),
            [dropped_warning(0, None, LINE_WIDTH, reason)],
            "{text}"
        );
    }
    let below = layer("user", &[(UP, "below({nope})")]);
    assert_eq!(
        dropped(&Theme::new(Mode::Dark).with(below)),
        [dropped_warning(
            0,
            None,
            UP,
            Reason::UnknownToken("nope".to_owned())
        )],
        "below an unknown token"
    );
}

#[test]
fn values_of_other_kinds_resolve_as_their_tokens_ask() {
    let theme = Theme::new(Mode::Light).with(layer(
        "user",
        &[
            (LINE_WIDTH, "-3"),
            (
                Token::Length(LengthToken::ThinLineWidth),
                "{width.focus} * 1.5",
            ),
            (Token::Length(LengthToken::FocusWidth), "{radius.small}"),
            (Token::Motion(MotionToken::Fast), "1.5"),
            (Token::Motion(MotionToken::Normal), "-5"),
            (Token::Motion(MotionToken::Slow), "1e20"),
            (Token::Knob(Knob::Density), "-2"),
            (Token::Knob(Knob::Contrast), "2 * 0.25"),
        ],
    ));
    assert_eq!(dropped(&theme), [], "everything resolves");
    assert_eq!(theme.length(LengthToken::LineWidth), 0.0, "at least 0");
    assert_eq!(
        theme.length(LengthToken::ThinLineWidth),
        3.0,
        "a length times a number"
    );
    assert_eq!(theme.length(LengthToken::FocusWidth), 2.0, "a length");
    assert_eq!(
        theme.length(LengthToken::SmallSpace),
        0.0,
        "a negative density"
    );
    assert_eq!(theme.motion(MotionToken::Fast), 2, "halves round up");
    assert_eq!(theme.motion(MotionToken::Normal), 0, "at least 0");
    assert_eq!(
        theme.motion(MotionToken::Slow),
        u32::MAX,
        "at most u32::MAX"
    );
    assert_eq!(
        theme.resolved(Token::Knob(Knob::Contrast)),
        Resolved::Number(0.5),
        "a product of numbers"
    );
}

#[test]
fn references_read_values_of_their_kind() {
    let doubled = Theme::new(Mode::Light).with(layer(
        "user",
        &[(Token::Motion(MotionToken::Slow), "{motion.fast} * 2.004")],
    ));
    assert_eq!(
        doubled.motion(MotionToken::Slow),
        200,
        "a duration times a number"
    );
    assert_eq!(
        doubled.resolved(Token::Motion(MotionToken::Fast)),
        Resolved::Duration(100),
        "a duration"
    );
    assert_eq!(
        doubled.resolved(UP),
        Resolved::Color(hex(0x08_80_6f)),
        "a colour"
    );
    assert_eq!(
        doubled.resolved(LINE_WIDTH),
        Resolved::Length(2.0),
        "a length"
    );
}

#[test]
fn a_mix_below_0_moves_away_and_stays_in_srgb() {
    let resolve = |text: &str| {
        Theme::new(Mode::Light)
            .with(layer("user", &[(UP, text)]))
            .color(ColorToken::Up)
    };
    assert_eq!(
        resolve("mix(#808080, #000000, -0.2)"),
        hex(0xa4_a4_a4),
        "away from the second colour below 0"
    );
    assert_eq!(
        resolve("mix(#808080, #000000, -7)"),
        resolve("mix(#808080, #000000, -1)"),
        "t from -1"
    );
    assert_eq!(
        resolve("mix(mix(#ffffff, #000000, -1), #000000, 0.5)"),
        resolve("mix(#ffffff, #000000, 0.5)"),
        "white can't get lighter, and what follows mixes from white"
    );
    assert_eq!(
        resolve("alpha(mix(oklch(0.6 0.1 200 / 0.3), #000000, 0), 0.5)").a,
        38,
        "at 0 the first colour stays unrounded"
    );
}

#[test]
fn colour_functions_blend_in_oklab_and_round_at_the_end() {
    let resolve = |text: &str| {
        Theme::new(Mode::Light)
            .with(layer("user", &[(UP, text)]))
            .color(ColorToken::Up)
    };
    assert_eq!(
        resolve("alpha(#ff0000, 0.5)").a,
        128,
        "half opacity rounds up"
    );
    assert_eq!(resolve("alpha(#ff000080, 0.5)").a, 64, "opacities multiply");
    assert_eq!(
        resolve("alpha(oklch(0.6 0.1 200 / 0.3), 0.5)").a,
        38,
        "0.15 of 255 is 38.25, with the OKLCH colour unrounded"
    );
    assert_eq!(resolve("alpha(#ff0000, 2)").a, 255, "t is at most 1");
    assert_eq!(resolve("alpha(#ff0000, -1)").a, 0, "and at least 0");
    assert_eq!(resolve("mix(#ff0000, #0000ff, 0)"), hex(0xff_00_00), "at 0");
    assert_eq!(resolve("mix(#ff0000, #0000ff, 7)"), hex(0x00_00_ff), "to 1");
    let grey = resolve("mix(#ffffff, #000000, 0.5)");
    assert_eq!(
        (grey.r, grey.g, grey.b),
        (99, 99, 99),
        "OKLab's middle grey"
    );
    assert_eq!(
        resolve("mix(#00000000, #0000ff, 0.5)"),
        Color {
            a: 128,
            ..hex(0xff)
        },
        "a clear end doesn't pull toward black"
    );
    assert_eq!(
        resolve("mix(#ff000000, #0000ff00, 0.5)").a,
        0,
        "two clear ends stay clear"
    );
    assert_eq!(
        resolve("mix(#ff000080, #0000ff80, 0.5)"),
        Color {
            a: 128,
            ..resolve("mix(#ff0000, #0000ff, 0.5)")
        },
        "ends equally see-through mix as opaque ones do"
    );
    assert_eq!(
        resolve("mix(oklch(0.7 0.1 30), oklch(0.7 0.1 30), 0.5)"),
        resolve("oklch(0.7 0.1 30)"),
        "a colour mixed with itself"
    );
}

#[test]
fn a_cycle_drops_the_topmost_value_on_it() {
    let both = layer("both", &[(UP, "{color.down}"), (DOWN, "{color.up}")]);
    let theme = theme(Mode::Dark, vec![both]);
    assert_eq!(
        dropped(&theme),
        [dropped_warning(0, None, UP, Reason::Cycle)],
        "a tie goes to the name that comes last"
    );
    assert_eq!(
        theme.color(ColorToken::Up),
        hex(0x26_a6_9a),
        "up is the base's"
    );
    assert_eq!(
        theme.color(ColorToken::Down),
        hex(0x26_a6_9a),
        "down follows it"
    );

    let lower = layer("lower", &[(UP, "{color.down}")]);
    let upper = layer("upper", &[(DOWN, "{color.up}")]);
    let theme = Theme::from_layers(Mode::Dark, vec![lower.clone(), upper.clone()]);
    assert_eq!(
        dropped(&theme),
        [dropped_warning(1, None, DOWN, Reason::Cycle)],
        "the upper layer's value goes"
    );
    assert_eq!(
        theme.color(ColorToken::Down),
        hex(0xef_53_50),
        "the base's down"
    );

    let mut mode = lower;
    mode.set_for(Mode::Dark, DOWN, Value::parse("{color.up}").unwrap());
    let theme = Theme::from_layers(Mode::Dark, vec![mode]);
    assert_eq!(
        dropped(&theme),
        [dropped_warning(0, Some(Mode::Dark), DOWN, Reason::Cycle)],
        "a value for one mode counts above the same layer's for both"
    );

    let knob = layer("knob", &[(Token::Knob(Knob::Canvas), "{color.background}")]);
    let theme = Theme::new(Mode::Light).with(knob);
    assert_eq!(
        dropped(&theme),
        [dropped_warning(
            0,
            None,
            Token::Knob(Knob::Canvas),
            Reason::Cycle
        )],
        "a cycle through the base drops the layer's value"
    );
    assert_eq!(
        theme.color(ColorToken::Background),
        hex(0xff_ff_ff),
        "white"
    );

    let selfish = Theme::new(Mode::Light).with(upper);
    assert_eq!(dropped(&selfish), [], "no cycle without the lower layer");
}

#[test]
fn every_cycle_is_broken_in_turn() {
    // Two cycles, which take two rounds.
    let layer = layer(
        "cycles",
        &[
            (UP, "{color.down}"),
            (DOWN, "{color.up}"),
            (LINE_WIDTH, "{width.thin}"),
            (Token::Length(LengthToken::ThinLineWidth), "{width.line}"),
        ],
    );
    let theme = Theme::new(Mode::Light).with(layer);
    let mut reasons: Vec<_> = dropped(&theme)
        .into_iter()
        .map(|warning| {
            let Warning::Dropped { token, reason, .. } = warning else {
                panic!("{warning:?}");
            };
            (token, reason)
        })
        .collect();
    reasons.sort_by_key(|(token, _)| *token);
    assert_eq!(
        reasons,
        [
            (UP, Reason::Cycle),
            (Token::Length(LengthToken::ThinLineWidth), Reason::Cycle)
        ],
        "one value from each cycle, the name that comes last"
    );
    assert_eq!(
        theme.length(LengthToken::LineWidth),
        1.0,
        "line follows thin"
    );
}

#[test]
fn a_cycle_under_below_drops_a_value_too() {
    let lower = layer("lower", &[(UP, "{color.down}"), (DOWN, "{color.up}")]);
    let upper = layer(
        "upper",
        &[
            (UP, "#00ff00"),
            (Token::Color(ColorToken::Line), "below({color.up})"),
        ],
    );
    let theme = theme(Mode::Light, vec![lower, upper]);
    assert_eq!(
        dropped(&theme),
        [dropped_warning(0, None, UP, Reason::Cycle)],
        "the cycle under the upper layer"
    );
    assert_eq!(
        theme.color(ColorToken::Up),
        hex(0x00_ff_00),
        "the upper's up"
    );
    assert_eq!(
        theme.color(ColorToken::Line),
        hex(0x08_80_6f),
        "the base's up"
    );
}

#[test]
fn a_base_value_too_wide_to_draw_takes_the_base_alone() {
    // 2e300 is finite as an f64 but not as the f32 a line is drawn in.
    let heavy = layer("heavy", &[(Token::Knob(Knob::Weight), "1e300")]);
    let theme = Theme::new(Mode::Light).with(heavy);
    assert_eq!(theme.length(LengthToken::LineWidth), 2.0, "the base's 2");
    assert_eq!(
        theme.length(LengthToken::ThinLineWidth),
        1.0,
        "the base's 1"
    );
    assert_eq!(
        theme.resolved(Token::Knob(Knob::Weight)),
        Resolved::Number(1e300),
        "the knob keeps its value"
    );
    assert_eq!(theme.source(LINE_WIDTH).origin, Origin::Base, "origin");
    let blamed = |token| Warning::BaseFailed {
        token: Token::Length(token),
        layer: 0,
        mode: None,
        set: Token::Knob(Knob::Weight),
        reason: Reason::NotFinite,
    };
    assert_eq!(
        theme.warnings(),
        [
            blamed(LengthToken::LineWidth),
            blamed(LengthToken::ThinLineWidth),
            blamed(LengthToken::DrawingWidth),
            blamed(LengthToken::IconLineWidth),
        ],
        "each names the layer and the knob"
    );
}

#[test]
fn a_failing_base_value_names_the_layer_value_it_read() {
    // The weight's own layer is to blame, not the density's it refers to.
    let dense = layer("dense", &[(Token::Knob(Knob::Density), "1e300")]);
    let heavy = layer("heavy", &[(Token::Knob(Knob::Weight), "{knob.density}")]);
    let theme = Theme::new(Mode::Dark).with(dense).with(heavy);
    assert_eq!(theme.length(LengthToken::LineWidth), 2.0, "the base's 2");
    let Some(Warning::BaseFailed {
        token,
        layer,
        mode,
        set,
        ..
    }) = theme.warnings().first()
    else {
        panic!("{:?}", theme.warnings());
    };
    assert_eq!(
        (*token, *layer, *mode, *set),
        (LINE_WIDTH, 1, None, Token::Knob(Knob::Weight))
    );
}

#[test]
fn a_length_too_large_for_f32_is_dropped() {
    let wide = layer("wide", &[(Token::Length(LengthToken::SmallSpace), "1e39")]);
    let theme = Theme::new(Mode::Light).with(wide);
    assert_eq!(theme.length(LengthToken::SmallSpace), 4.0, "the base's 4");
    assert_eq!(
        theme.warnings(),
        [dropped_warning(
            0,
            None,
            Token::Length(LengthToken::SmallSpace),
            Reason::NotFinite
        )],
        "dropped"
    );
    let largest = layer(
        "largest",
        &[(
            Token::Length(LengthToken::SmallSpace),
            "3.4028234663852886e38",
        )],
    );
    let theme = Theme::new(Mode::Light).with(largest);
    assert_eq!(
        theme.length(LengthToken::SmallSpace),
        f32::MAX,
        "f32::MAX fits"
    );
    assert_eq!(theme.warnings(), [], "nothing dropped");
}

#[test]
fn layers_go_on_top() {
    let base = Theme::new(Mode::Light);
    let chart = layer("chart", &[(UP, "#010203"), (LINE_WIDTH, "1")]);
    let themed = base.with(chart.clone());
    assert_eq!(themed.color(ColorToken::Up), hex(0x01_02_03), "the chart's");
    assert_eq!(themed.length(LengthToken::LineWidth), 1.0, "length");
    assert_eq!(base.layers(), [], "the base is unchanged");
    let mut pushed = base.clone();
    pushed.push(chart);
    assert_eq!(pushed, themed, "push and with agree");
    assert_eq!(pushed.pop().as_ref(), themed.layers().last());
    assert_eq!(pushed, base, "pop restores the base values");
    assert_eq!(pushed.pop(), None);
    let mut empty = Layer::new("empty");
    assert!(empty.is_empty(), "nothing set");
    empty.set_for(Mode::Dark, UP, Value::from(hex(1)));
    assert!(!empty.is_empty(), "a dark value");
    let mut light = Layer::new("light");
    light.set_for(Mode::Light, UP, Value::from(hex(1)));
    assert!(!light.is_empty(), "a light value");
    assert!(
        !layer("both", &[(UP, "#000000")]).is_empty(),
        "a value for both"
    );
}

#[test]
fn paints_and_lengths_resolve_through_the_theme() {
    let pink = Color::rgb(255, 0, 255);
    let theme = Theme::new(Mode::Light);
    assert_eq!(theme.paint(Paint::Color(pink), 0), pink, "a colour stays");
    assert_eq!(
        theme.paint(ColorToken::Text.into(), 0),
        hex(0x13_17_22),
        "a token resolves"
    );
    assert_eq!(theme.pixels(Length::Pixels(7.0)), 7.0_f32, "pixels stay");
    assert_eq!(
        theme.pixels(LengthToken::TextXl.into()),
        16.0_f32,
        "a length token resolves"
    );
    assert_eq!(Paint::from(pink), Paint::Color(pink), "from a colour");
    assert_eq!(Length::from(3.0), Length::Pixels(3.0), "from pixels");
}

#[test]
fn built_in_themes_set_their_mode_and_layers() {
    let cases = [
        (BuiltIn::Default, Mode::Dark, Mode::Dark, 0),
        (BuiltIn::Default, Mode::Light, Mode::Light, 0),
        (BuiltIn::Light, Mode::Dark, Mode::Light, 0),
        (BuiltIn::Dark, Mode::Light, Mode::Dark, 0),
        (BuiltIn::ColorBlind, Mode::Dark, Mode::Light, 1),
    ];
    for (built_in, picked, mode, layers) in cases {
        let theme = built_in.theme(picked);
        assert_eq!(theme.mode(), mode, "{built_in} picked {picked}");
        assert_eq!(theme.layers().len(), layers, "{built_in}");
    }
}

#[test]
fn reasons_explain_themselves() {
    let cases = [
        (
            Reason::UnknownToken("a".to_owned()),
            "no token is called `a`",
        ),
        (Reason::WrongKind, "the kinds don't fit"),
        (Reason::NotFinite, "the result isn't a finite number"),
        (
            Reason::BadCall("f".to_owned()),
            "`f` isn't a function, or has the wrong number of values",
        ),
        (Reason::Cycle, "it refers back to itself"),
    ];
    for (reason, message) in cases {
        assert_eq!(reason.to_string(), message, "{reason:?}");
    }
}

fn assert_palette_defaults_match_base(base: &Theme, mode: Mode) {
    assert_eq!(
        base.color(ColorToken::PaletteSurface),
        base.color(ColorToken::surface(base.raised_step(1))),
        "{mode}: the surface of a raised panel"
    );
    for step in 0..=Theme::TOP_STEP {
        assert_eq!(
            base.paint(Paint::Token(ColorToken::PaletteSelectedRow), step),
            base.paint(Paint::Token(ColorToken::SelectedRow), step),
            "{mode} step {step}: selected row follows SelectedRow"
        );
    }
    assert_eq!(
        base.color(ColorToken::PaletteText),
        base.color(ColorToken::Text),
        "{mode}: text follows Text"
    );
    assert_eq!(
        base.length(LengthToken::PaletteRadius),
        base.length(LengthToken::LargeRadius),
        "{mode}: radius follows LargeRadius"
    );
    assert_eq!(
        base.length(LengthToken::PaletteWidth),
        560.0,
        "{mode}: default width"
    );
    assert_eq!(
        base.length(LengthToken::PaletteRowHeight),
        2.0 * base.length(LengthToken::TextMd),
        "{mode}: row height follows TextMd"
    );
}

#[test]
fn palette_tokens_default_to_trust_screen_roles_in_both_modes() {
    let expected_sources = [
        (
            Token::Color(ColorToken::PaletteSelectedRow),
            "{color.selected-row}",
        ),
        (Token::Color(ColorToken::PaletteText), "{color.text}"),
        (Token::Length(LengthToken::PaletteRadius), "{radius.large}"),
        (Token::Length(LengthToken::PaletteWidth), "560"),
        (
            Token::Length(LengthToken::PaletteRowHeight),
            "2 * {size.text-md}",
        ),
    ];
    for mode in Mode::ALL {
        let base = Theme::new(mode);
        assert_eq!(base.warnings(), [], "{mode}");
        let surface = match mode {
            Mode::Light => "{color.surface-2}",
            Mode::Dark => "{color.surface-1}",
        };
        let surface = (Token::Color(ColorToken::PaletteSurface), surface);
        for (token, written) in expected_sources.into_iter().chain([surface]) {
            let source = base.source(token);
            assert_eq!(source.origin, Origin::Base, "{mode} {token:?}");
            assert_eq!(source.value.to_string(), written, "{mode} {token:?}");
        }
        assert_palette_defaults_match_base(&base, mode);
    }
}

#[test]
fn overriding_base_roles_propagates_to_palette_tokens() {
    for mode in Mode::ALL {
        let base_override = layer(
            "roles",
            &[
                (
                    Token::Color(ColorToken::surface(Theme::new(mode).raised_step(1))),
                    "#202428",
                ),
                (Token::Color(ColorToken::SelectedRow), "#303840"),
                (Token::Color(ColorToken::Text), "#f0f4f8"),
                (Token::Length(LengthToken::LargeRadius), "12"),
                (Token::Length(LengthToken::TextMd), "15"),
            ],
        );
        let themed = Theme::new(mode).with(base_override);
        assert_eq!(
            themed.color(ColorToken::PaletteSurface),
            hex(0x20_24_28),
            "{mode}: surface follows the raised surface"
        );
        assert_eq!(
            themed.paint(Paint::Token(ColorToken::PaletteSelectedRow), 1),
            hex(0x30_38_40),
            "{mode}: selected row follows SelectedRow override"
        );
        assert_eq!(
            themed.color(ColorToken::PaletteText),
            hex(0xf0_f4_f8),
            "{mode}: text follows Text override"
        );
        assert_eq!(
            themed.length(LengthToken::PaletteRadius),
            12.0,
            "{mode}: radius follows LargeRadius override"
        );
        assert_eq!(
            themed.length(LengthToken::PaletteRowHeight),
            30.0,
            "{mode}: row height follows TextMd override"
        );
    }
}

fn assert_base_roles_untouched(themed: &Theme, base: &Theme, mode: Mode) {
    assert_eq!(
        themed.color(ColorToken::Surface1),
        base.color(ColorToken::Surface1),
        "{mode}: Surface1 untouched"
    );
    assert_eq!(
        themed.paint(Paint::Token(ColorToken::SelectedRow), 1),
        base.paint(Paint::Token(ColorToken::SelectedRow), 1),
        "{mode}: SelectedRow untouched"
    );
    assert_eq!(
        themed.color(ColorToken::Text),
        base.color(ColorToken::Text),
        "{mode}: Text untouched"
    );
    assert_eq!(
        themed.length(LengthToken::LargeRadius),
        base.length(LengthToken::LargeRadius),
        "{mode}: LargeRadius untouched"
    );
    assert_eq!(
        themed.length(LengthToken::TextMd),
        base.length(LengthToken::TextMd),
        "{mode}: TextMd untouched"
    );
}

#[test]
fn overriding_palette_tokens_restyles_palette_alone() {
    let text = "\
color.palette-surface = \"#101014\"
color.palette-selected-row = \"#221810\"
color.palette-text = \"#f4f4f5\"
radius.palette = 14
width.palette = 640
height.palette-row = 36
";
    for mode in Mode::ALL {
        let base = Theme::new(mode);
        let file = super::ThemeFile::parse("dark-palette", text).unwrap();
        let written = file.to_string();
        assert_eq!(
            super::ThemeFile::parse("dark-palette", &written).unwrap(),
            file,
            "{mode}: theme file round-trips palette tokens"
        );
        let themed = Theme::from_layers(mode, vec![file.layer]);
        assert_eq!(
            themed.warnings(),
            [],
            "{mode}: high-contrast palette warns nothing"
        );
        assert_eq!(
            themed.color(ColorToken::PaletteSurface),
            hex(0x10_10_14),
            "{mode}: palette surface overridden"
        );
        assert_eq!(
            themed.paint(Paint::Token(ColorToken::PaletteSelectedRow), 1),
            hex(0x22_18_10),
            "{mode}: palette selected row overridden"
        );
        assert_eq!(
            themed.color(ColorToken::PaletteText),
            hex(0xf4_f4_f5),
            "{mode}: palette text overridden"
        );
        assert_eq!(
            themed.length(LengthToken::PaletteRadius),
            14.0,
            "{mode}: palette radius overridden"
        );
        assert_eq!(
            themed.length(LengthToken::PaletteWidth),
            640.0,
            "{mode}: palette width overridden"
        );
        assert_eq!(
            themed.length(LengthToken::PaletteRowHeight),
            36.0,
            "{mode}: palette row height overridden"
        );
        assert_base_roles_untouched(&themed, &base, mode);
    }
}

/// `every_built_in_theme_meets_wcag_aa` measures each pair of the check. A text field draws its
/// selected text in these two, on any surface up to a dialog's.
#[test]
fn the_contrast_check_covers_a_fields_selected_text() {
    let checked = pairs(1);
    for step in 0..=3 {
        let selected_text = Pair {
            front: ColorToken::SelectedRowText,
            back: ColorToken::SelectedRow,
            step,
            minimum: 4.5,
        };
        assert!(checked.contains(&selected_text), "step {step}");
    }
}

#[test]
fn palette_contrast_checks_text_on_surface_and_selected_row() {
    let bad_surface = layer(
        "bad-surface",
        &[
            (Token::Color(ColorToken::PaletteSurface), "#18181b"),
            (Token::Color(ColorToken::PaletteText), "#27272a"),
        ],
    );
    let themed = Theme::new(Mode::Light).with(bad_surface);
    let has_surface_warning = themed.warnings().iter().any(|warning| {
        matches!(
            warning,
            Warning::LowContrast {
                front: ColorToken::PaletteText,
                back: ColorToken::PaletteSurface,
                step: 2,
                minimum,
                ..
            } if *minimum == 4.5
        )
    });
    assert!(
        has_surface_warning,
        "low contrast between palette text and surface warns: {:?}",
        themed.warnings()
    );

    let bad_selected = layer(
        "bad-selected",
        &[
            (Token::Color(ColorToken::PaletteSurface), "#101010"),
            (Token::Color(ColorToken::PaletteSelectedRow), "#e5e5e5"),
            (Token::Color(ColorToken::PaletteText), "#ffffff"),
        ],
    );
    let themed = Theme::new(Mode::Dark).with(bad_selected);
    let has_selected_warning = themed.warnings().iter().any(|warning| {
        matches!(
            warning,
            Warning::LowContrast {
                front: ColorToken::PaletteText,
                back: ColorToken::PaletteSelectedRow,
                step: 1,
                minimum,
                ..
            } if *minimum == 4.5
        )
    });
    assert!(
        has_selected_warning,
        "low contrast between palette text and selected row warns: {:?}",
        themed.warnings()
    );
}

#[test]
fn a_palettes_selected_row_is_measured_on_the_palettes_own_surface() {
    let own = [
        (Token::Color(ColorToken::PaletteSurface), "#101014"),
        (Token::Color(ColorToken::PaletteText), "#ffffff"),
    ];
    let clashes = |theme: &Theme| {
        theme.warnings().iter().any(|warning| {
            matches!(
                warning,
                Warning::LowContrast {
                    front: ColorToken::PaletteText,
                    back: ColorToken::PaletteSelectedRow,
                    ..
                }
            )
        })
    };
    let washed = Theme::new(Mode::Light).with(layer("dark palette", &own));
    assert!(
        !clashes(&washed),
        "a wash of ink over the dark palette keeps its white text"
    );
    let mut opaque = layer("opaque row", &own);
    opaque.set(
        ColorToken::SelectedRow,
        Value::parse("{color.surface-3}").unwrap(),
    );
    let pale = Theme::new(Mode::Light).with(opaque);
    assert!(
        clashes(&pale),
        "the row the palette inherits is pale: {:?}",
        pale.warnings()
    );
}

#[test]
fn a_see_through_surface_is_laid_over_the_background_once() {
    let ratio_on = |back: ColorToken, glass: &str| {
        let layer = layer(
            "glass",
            &[
                (Token::Color(ColorToken::Surface1), glass),
                (Token::Color(ColorToken::Text), "#ffffff"),
            ],
        );
        let theme = Theme::from_layers(Mode::Light, vec![layer]);
        theme.warnings().iter().find_map(|warning| {
            let Warning::LowContrast {
                front: ColorToken::Text,
                back: measured,
                ratio,
                ..
            } = warning
            else {
                return None;
            };
            (*measured == back).then_some(*ratio)
        })
    };
    let white = Color::rgb(255, 255, 255);
    // Black at half opacity over white is a mid grey.
    let grey = white.contrast(Color::rgb(127, 127, 127));
    for back in [ColorToken::Surface1, ColorToken::Chrome] {
        let ratio = ratio_on(back, "#00000080").unwrap_or_default();
        assert!((ratio - grey).abs() < 1e-9, "{back:?}: {ratio}");
    }
}
