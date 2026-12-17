use achart_draw::theme::{ColorToken, Layer, Mode, Theme};
use achart_draw::{Color, Oklch};

use super::{MIN_TEXT_CONTRAST, TrustMark, TrustMarkError, contrast_ratio, linear_channel};

const TEAL: Color = Color::rgb(0x0d, 0x94, 0x88);

#[test]
fn valid_symbols_and_opaque_srgb_colours_succeed() {
    let cases = [
        ("◆", Color::rgb(0x0d, 0x94, 0x88), "diamond"),
        ("★", Color::rgb(0xff, 0xc4, 0x00), "star"),
        ("A", Color::rgb(0, 0, 0), "ascii letter on black"),
        ("TK", Color::rgb(255, 255, 255), "monogram on white"),
        ("🦊", Color::rgb(0xe0, 0x5d, 0x20), "non-bmp symbol"),
        (
            "☀\u{fe0f}",
            Color::rgb(0xf5, 0x9e, 0x0b),
            "variation selector",
        ),
        (
            "❤\u{fe0f}\u{200d}🔥",
            Color::rgb(0xdc, 0x26, 0x26),
            "zwj emoji sequence",
        ),
        ("a\u{200c}b", TEAL, "zwnj inside visible text"),
        ("1234567890123456", TEAL, "exact 16 ascii bytes"),
        ("◆◆◆◆◆!", TEAL, "exact 16 utf-8 bytes"),
        ("🦊🦊🦊🦊", TEAL, "four 4-byte symbols"),
    ];
    for (symbol, color, case) in cases {
        let mark = TrustMark::new(symbol, color).unwrap_or_else(|err| panic!("{case}: {err}"));
        assert_eq!(mark.symbol(), symbol, "{case}: symbol");
        assert_eq!(mark.color(), color, "{case}: color");
        assert_eq!(
            Color::from_oklch(mark.oklch()),
            color,
            "{case}: oklch round-trip"
        );
    }
}

#[test]
fn invalid_symbols_are_refused() {
    let max = TrustMark::MAX_SYMBOL_BYTES;
    let cases = [
        ("", TrustMarkError::EmptySymbol, "empty"),
        (
            "12345678901234567",
            TrustMarkError::SymbolTooLong { len: 17, max },
            "17 ascii bytes",
        ),
        (
            "🦊🦊🦊🦊🦊",
            TrustMarkError::SymbolTooLong { len: 20, max },
            "20 utf-8 bytes",
        ),
        ("\0", TrustMarkError::ControlCharacter, "nul"),
        ("\n", TrustMarkError::ControlCharacter, "newline"),
        ("\r", TrustMarkError::ControlCharacter, "carriage return"),
        ("\t", TrustMarkError::ControlCharacter, "tab"),
        ("\x1b", TrustMarkError::ControlCharacter, "escape"),
        ("\x7f", TrustMarkError::ControlCharacter, "delete"),
        ("\u{0085}", TrustMarkError::ControlCharacter, "c1 control"),
        (
            "◆\n",
            TrustMarkError::ControlCharacter,
            "symbol with newline",
        ),
        (" ", TrustMarkError::Whitespace, "space"),
        ("   ", TrustMarkError::Whitespace, "spaces"),
        (" ◆", TrustMarkError::Whitespace, "leading space"),
        ("◆ ", TrustMarkError::Whitespace, "trailing space"),
        ("a b", TrustMarkError::Whitespace, "inner space"),
        ("\u{00a0}", TrustMarkError::Whitespace, "nbsp"),
        ("\u{3000}", TrustMarkError::Whitespace, "ideographic space"),
    ];
    for (symbol, expected, case) in cases {
        assert_eq!(TrustMark::new(symbol, TEAL), Err(expected), "{case}");
    }
}

#[test]
fn bidi_controls_and_invisible_format_chars_are_refused() {
    let cases = [
        ("\u{00ad}", "soft hyphen"),
        ("◆\u{00ad}", "symbol with soft hyphen"),
        ("\u{061c}", "arabic letter mark"),
        ("\u{200b}", "zero-width space"),
        ("\u{200e}", "left-to-right mark"),
        ("\u{200f}", "right-to-left mark"),
        ("\u{202a}", "left-to-right embedding"),
        ("\u{202c}", "pop directional formatting"),
        ("\u{202e}", "right-to-left override"),
        ("◆\u{202e}", "symbol with bidi override"),
        ("\u{2060}", "word joiner"),
        ("\u{2066}", "left-to-right isolate"),
        ("\u{2069}", "pop directional isolate"),
        ("\u{feff}", "bom"),
    ];
    for (symbol, case) in cases {
        assert_eq!(
            TrustMark::new(symbol, TEAL),
            Err(TrustMarkError::ControlCharacter),
            "{case}"
        );
    }
}

#[test]
fn joiner_and_variation_selector_only_symbols_are_refused() {
    let max = TrustMark::MAX_SYMBOL_BYTES;
    let cases = [
        (
            "\u{200c}",
            TrustMarkError::EmptySymbol,
            "zero-width non-joiner alone",
        ),
        (
            "\u{200d}",
            TrustMarkError::EmptySymbol,
            "zero-width joiner alone",
        ),
        (
            "\u{fe00}",
            TrustMarkError::EmptySymbol,
            "variation selector 1 alone",
        ),
        (
            "\u{fe0e}",
            TrustMarkError::EmptySymbol,
            "text variation selector alone",
        ),
        (
            "\u{fe0f}",
            TrustMarkError::EmptySymbol,
            "emoji variation selector alone",
        ),
        (
            "\u{200d}\u{fe0f}",
            TrustMarkError::EmptySymbol,
            "joiner and variation selector only",
        ),
        (
            "\u{200d}\u{200d}\u{200d}\u{200d}\u{200d}\u{200d}",
            TrustMarkError::SymbolTooLong { len: 18, max },
            "overlong joiner sequence hits length check first",
        ),
        (
            "\u{200d}\u{200b}",
            TrustMarkError::ControlCharacter,
            "joiner with zero-width space hits control check",
        ),
        (
            "\u{200d} ",
            TrustMarkError::Whitespace,
            "joiner with space hits whitespace check",
        ),
    ];
    for (symbol, expected, case) in cases {
        assert_eq!(TrustMark::new(symbol, TEAL), Err(expected), "{case}");
    }
}

#[test]
fn translucent_srgb_colours_are_refused_after_symbol_checks() {
    let transparent = |a| Color {
        r: 10,
        g: 20,
        b: 30,
        a,
    };
    for (a, case) in [
        (0, "fully transparent"),
        (128, "half transparent"),
        (254, "one step below opaque"),
    ] {
        assert_eq!(
            TrustMark::new("◆", transparent(a)),
            Err(TrustMarkError::NotOpaque),
            "{case}"
        );
    }
    // Check order: length before control/whitespace, control before whitespace, symbol before colour.
    assert_eq!(
        TrustMark::new("                 ", transparent(0)),
        Err(TrustMarkError::SymbolTooLong {
            len: 17,
            max: TrustMark::MAX_SYMBOL_BYTES,
        }),
        "overlong wins over whitespace and alpha"
    );
    assert_eq!(
        TrustMark::new(" \n", transparent(0)),
        Err(TrustMarkError::ControlCharacter),
        "control wins over whitespace and alpha"
    );
}

#[test]
fn valid_oklch_colours_convert_and_round_trip() {
    let oklch = |lightness, chroma, hue| Oklch {
        lightness,
        chroma,
        hue,
        alpha: 1.0,
    };
    let cases = [
        (oklch(0.0, 0.0, 0.0), "black"),
        (oklch(1.0, 0.0, 0.0), "white"),
        (oklch(0.62, 0.15, 160.0), "emerald"),
        (
            oklch(0.75, 0.45, 30.0),
            "out-of-gamut positive chroma maps into sRGB",
        ),
        (oklch(0.55, 0.12, -45.0), "negative finite hue"),
        (oklch(0.55, 0.12, 420.0), "hue above 360"),
    ];
    for (color, case) in cases {
        let mark = TrustMark::from_oklch("◆", color).unwrap_or_else(|err| panic!("{case}: {err}"));
        assert_eq!(mark.color(), Color::from_oklch(color), "{case}");
        assert_eq!(mark.color().a, u8::MAX, "{case}: opaque");
    }

    for color in [
        Color::rgb(0, 0, 0),
        Color::rgb(255, 255, 255),
        Color::rgb(128, 128, 128),
        TEAL,
        Color::rgb(0xe8, 0x9b, 0x2d),
    ] {
        let mark = TrustMark::from_oklch("★", color.to_oklch())
            .unwrap_or_else(|err| panic!("{color:?} round-trip failed: {err}"));
        assert_eq!(mark.color(), color, "{color:?}");
        let back = mark.oklch();
        assert!(
            (0.0..=1.0).contains(&back.lightness),
            "{color:?}: oklch lightness stays in 0..=1 ({})",
            back.lightness
        );
    }
}

#[test]
fn invalid_oklch_parts_are_refused() {
    let color = |lightness, chroma, hue, alpha| Oklch {
        lightness,
        chroma,
        hue,
        alpha,
    };
    let cases = [
        (color(-0.01, 0.14, 180.0, 1.0), "negative lightness"),
        (color(1.01, 0.14, 180.0, 1.0), "lightness above 1"),
        (color(f64::NAN, 0.14, 180.0, 1.0), "nan lightness"),
        (color(f64::INFINITY, 0.14, 180.0, 1.0), "inf lightness"),
        (
            color(f64::NEG_INFINITY, 0.14, 180.0, 1.0),
            "neg inf lightness",
        ),
        (color(0.6, -0.001, 180.0, 1.0), "negative chroma"),
        (color(0.6, f64::NAN, 180.0, 1.0), "nan chroma"),
        (color(0.6, f64::INFINITY, 180.0, 1.0), "inf chroma"),
        (color(0.6, 0.14, f64::NAN, 1.0), "nan hue"),
        (color(0.6, 0.14, f64::INFINITY, 1.0), "inf hue"),
        (color(0.6, 0.14, f64::NEG_INFINITY, 1.0), "neg inf hue"),
        (color(0.6, 0.14, 180.0, -0.1), "negative alpha"),
        (color(0.6, 0.14, 180.0, 1.01), "alpha above 1"),
        (color(0.6, 0.14, 180.0, f64::NAN), "nan alpha"),
        (color(0.6, 0.14, 180.0, f64::INFINITY), "inf alpha"),
    ];
    for (bad, case) in cases {
        assert_eq!(
            TrustMark::from_oklch("◆", bad),
            Err(TrustMarkError::InvalidOklch),
            "{case}"
        );
    }
    assert_eq!(
        TrustMark::from_oklch("", color(f64::NAN, 0.14, 180.0, 1.0)),
        Err(TrustMarkError::EmptySymbol),
        "symbol check runs before colour check"
    );
}

#[test]
fn translucent_oklch_colours_are_refused() {
    for (alpha, case) in [
        (0.0, "zero alpha"),
        (0.5, "half alpha"),
        (0.999, "nearly opaque"),
    ] {
        let color = Oklch {
            lightness: 0.6,
            chroma: 0.14,
            hue: 180.0,
            alpha,
        };
        assert_eq!(
            TrustMark::from_oklch("◆", color),
            Err(TrustMarkError::NotOpaque),
            "{case}"
        );
    }
}

#[test]
fn error_messages_describe_each_failure() {
    let errors = [
        TrustMarkError::EmptySymbol,
        TrustMarkError::SymbolTooLong { len: 20, max: 16 },
        TrustMarkError::ControlCharacter,
        TrustMarkError::Whitespace,
        TrustMarkError::NotOpaque,
        TrustMarkError::InvalidOklch,
    ];
    for error in errors {
        let message = error.to_string();
        assert!(!message.is_empty(), "{error:?} has a message");
    }
    assert!(
        TrustMarkError::SymbolTooLong { len: 20, max: 16 }
            .to_string()
            .contains("20"),
        "too-long message gives the byte length"
    );
}

#[test]
fn contrast_ratio_matches_wcag_reference_values() {
    let black = Color::rgb(0, 0, 0);
    let white = Color::rgb(255, 255, 255);
    assert!(
        (contrast_ratio(black, white) - 21.0).abs() < 1e-9,
        "black on white: {}",
        contrast_ratio(black, white)
    );
    assert!(
        (contrast_ratio(white, black) - 21.0).abs() < 1e-9,
        "symmetry"
    );
    assert!(
        (contrast_ratio(TEAL, TEAL) - 1.0).abs() < 1e-12,
        "same colour has contrast 1"
    );
    assert!(
        linear_channel(0).abs() < 1e-12,
        "linear(0) = {}",
        linear_channel(0)
    );
    let ten = (10.0 / 255.0) / 12.92;
    assert!(
        (linear_channel(10) - ten).abs() < 1e-9,
        "linear(10) = {}, expected {ten}",
        linear_channel(10)
    );
    // Reference sRGB transfer for 128/255: ((128/255 + 0.055) / 1.055)^2.4 ≈ 0.21586050011389926.
    assert!(
        (linear_channel(128) - 0.215_860_500_113_899_26).abs() < 1e-9,
        "linear(128) = {}",
        linear_channel(128)
    );
    assert!(
        (linear_channel(255) - 1.0).abs() < 1e-9 && linear_channel(255) <= 1.0,
        "linear(255) = {}",
        linear_channel(255)
    );
    // Primary channels verify each WCAG luminance weight (0.2126 R, 0.7152 G, 0.0722 B).
    let primaries = [
        (Color::rgb(255, 0, 0), (0.2126 + 0.05) / 0.05, "red"),
        (Color::rgb(0, 255, 0), (0.7152 + 0.05) / 0.05, "green"),
        (Color::rgb(0, 0, 255), (0.0722 + 0.05) / 0.05, "blue"),
    ];
    for (color, expected, case) in primaries {
        let ratio = contrast_ratio(color, black);
        assert!(
            (ratio - expected).abs() < 1e-6,
            "{case}: {ratio}, expected {expected}"
        );
    }
    for byte in 1..=u8::MAX {
        assert!(
            linear_channel(byte) > linear_channel(byte - 1),
            "monotonic at {byte}"
        );
    }
}

#[test]
fn badge_ink_meets_wcag_aa_across_srgb_in_light_and_dark_themes() {
    let themes = [
        (Theme::new(Mode::Light), "light"),
        (Theme::new(Mode::Dark), "dark"),
    ];
    // Sample every 17th channel value (0, 17, 34, ..., 255): 4096 colours covering black, white,
    // mid-greys, primaries and pastels.
    for (theme, mode) in &themes {
        for r in (0..=255_u8).step_by(17) {
            for g in (0..=255_u8).step_by(17) {
                for b in (0..=255_u8).step_by(17) {
                    let color = Color::rgb(r, g, b);
                    let mark = TrustMark::new("◆", color).unwrap();
                    let ink = mark.ink(theme);
                    assert_eq!(ink.a, u8::MAX, "{mode} {color:?}: ink is opaque");
                    let ratio = contrast_ratio(ink, color);
                    assert!(
                        ratio >= MIN_TEXT_CONTRAST,
                        "{mode} {color:?}: ink {ink:?} contrast {ratio} < {MIN_TEXT_CONTRAST}"
                    );
                }
            }
        }
        // Check exact crossover grey and both theme Surface1 colours too.
        for color in [
            Color::rgb(0x76, 0x76, 0x76),
            theme.color(ColorToken::Surface1),
        ] {
            let mark = TrustMark::new("◆", color).unwrap();
            let ink = mark.ink(theme);
            let ratio = contrast_ratio(ink, color);
            assert!(
                ratio >= MIN_TEXT_CONTRAST,
                "{mode} {color:?}: contrast {ratio}"
            );
        }
    }
}

#[test]
fn badge_ink_prefers_theme_colours_and_falls_back_to_black_or_white() {
    let light = Theme::new(Mode::Light);
    let dark = Theme::new(Mode::Dark);

    // Bright yellow prefers the theme's dark ink (`Text` in light, `Background` in dark).
    let yellow = TrustMark::new("★", Color::rgb(0xff, 0xd0, 0x00)).unwrap();
    assert_eq!(
        yellow.ink(&light),
        light.color(ColorToken::Text),
        "bright fill on light theme uses theme text"
    );
    assert_eq!(
        yellow.ink(&dark),
        dark.color(ColorToken::Background),
        "bright fill on dark theme uses theme background"
    );

    // Dark navy prefers the theme's light colour (`Background` in light, `Text` in dark).
    let navy = TrustMark::new("◆", Color::rgb(0x14, 0x24, 0x5c)).unwrap();
    assert_eq!(
        navy.ink(&light),
        light.color(ColorToken::Background),
        "dark fill on light theme uses theme background"
    );
    assert_eq!(
        navy.ink(&dark),
        dark.color(ColorToken::Text),
        "dark fill on dark theme uses theme text"
    );

    // Crossover grey `#767676`: dark theme's Text (`#d1d4dc`) and Background (`#131722`) both
    // fall below 4.5:1, so ink falls back to pure black (`>= 4.58:1`).
    let crossover = TrustMark::new("◆", Color::rgb(0x76, 0x76, 0x76)).unwrap();
    assert_eq!(
        crossover.ink(&dark),
        Color::rgb(0, 0, 0),
        "falls back to black when theme colours fall short"
    );

    // Mid-dark grey `#5e5e5e`: dark theme's Text (`#d1d4dc`) and Background (`#131722`) both
    // fall below 4.5:1, while pure white reaches ~6.4:1.
    let mid_dark = TrustMark::new("◆", Color::rgb(0x5e, 0x5e, 0x5e)).unwrap();
    assert_eq!(
        mid_dark.ink(&dark),
        Color::rgb(255, 255, 255),
        "falls back to white when white beats black"
    );
}

#[test]
fn badge_ink_skips_translucent_theme_colours() {
    let yellow = TrustMark::new("★", Color::rgb(0xff, 0xd0, 0x00)).unwrap();
    let mut layer = Layer::new("translucent");
    layer.set(
        ColorToken::Text,
        Color {
            r: 0,
            g: 0,
            b: 0,
            a: 128,
        },
    );
    layer.set(
        ColorToken::Background,
        Color {
            r: 255,
            g: 255,
            b: 255,
            a: 128,
        },
    );
    let custom = Theme::new(Mode::Light).with(layer);
    assert_eq!(
        yellow.ink(&custom),
        Color::rgb(0, 0, 0),
        "translucent theme colours are skipped"
    );
}
