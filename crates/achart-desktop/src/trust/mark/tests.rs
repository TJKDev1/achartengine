use achart_draw::theme::{ColorToken, Mode, Theme};
use achart_draw::{Color, Oklch};

use super::{TrustMark, TrustMarkError};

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
        ("◆\u{2800}", "symbol with the empty braille pattern"),
        ("\u{3164}", "hangul filler"),
        ("\u{e0041}", "tag letter"),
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
            "\u{fe0f}◆",
            TrustMarkError::EmptySymbol,
            "variation selector before the symbol",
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
                    let ratio = ink.contrast(color);
                    assert!(
                        ratio >= 4.5,
                        "{mode} {color:?}: ink {ink:?} contrast {ratio} < 4.5"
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
            let ratio = ink.contrast(color);
            assert!(ratio >= 4.5, "{mode} {color:?}: contrast {ratio}");
        }
    }
}
