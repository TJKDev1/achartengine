#![expect(clippy::float_cmp, reason = "the lengths compared are exact in f32")]

use super::{ColorToken, FileError, LengthToken, MotionToken, Overrides, Palette, Problem, Theme};
use crate::{Color, Length, Paint};
use alloc::borrow::ToOwned;
use alloc::string::ToString;
use alloc::vec::Vec;

extern crate std;

/// WCAG 2's contrast ratio between two opaque colours, from 1 (the same) to 21 (black on
/// white).
fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// WCAG 2's relative luminance of an sRGB colour, from 0 (black) to 1 (white).
fn luminance(color: Color) -> f64 {
    #[expect(
        clippy::disallowed_methods,
        reason = "a test of thresholds with margins, where the last bits of powf don't matter"
    )]
    let linear = |channel: u8| {
        let c = f64::from(channel) / 255.0;
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

#[test]
fn contrast_matches_wcag_examples() {
    let black = Color::rgb(0, 0, 0);
    let white = Color::rgb(255, 255, 255);
    let cases = [
        (black, white, 21.0, "black on white"),
        (white, white, 1.0, "a colour on itself"),
        (
            Color::rgb(0x76, 0x76, 0x76),
            white,
            4.54,
            "the lightest grey AA allows",
        ),
        (
            Color::rgb(0x77, 0x77, 0x77),
            white,
            4.48,
            "one step lighter fails",
        ),
        (Color::rgb(0x00, 0x00, 0xff), white, 8.59, "blue"),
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

/// Text needs 4.5 to 1 against what it's drawn on (WCAG 1.4.3), and the marks of data,
/// drawings and controls need 3 to 1 (WCAG 1.4.11). A handle's outline marks it against the
/// chart, so its fill needs 3 to 1 against the outline.
#[test]
fn every_palette_meets_wcag_aa() {
    let text = [ColorToken::Text, ColorToken::TextMuted];
    let marks = [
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
    let mut pairs: Vec<(ColorToken, ColorToken, f64)> = alloc::vec![
        (ColorToken::OnAccent, ColorToken::Accent, 4.5),
        (ColorToken::HandleFill, ColorToken::HandleOutline, 3.0),
    ];
    for back in [ColorToken::Background, ColorToken::Surface] {
        pairs.extend(text.map(|front| (front, back, 4.5)));
        pairs.extend(marks.map(|front| (front, back, 3.0)));
    }
    for palette in Palette::ALL {
        for &(front, back, minimum) in &pairs {
            let (front_color, back_color) = (palette.color(front), palette.color(back));
            assert_eq!(front_color.a, 255, "{palette}: {front:?} is opaque");
            assert_eq!(back_color.a, 255, "{palette}: {back:?} is opaque");
            let ratio = contrast(front_color, back_color);
            assert!(
                ratio >= minimum,
                "{palette}: {front:?} on {back:?} has contrast {ratio:.2}, below {minimum}"
            );
        }
    }
}

#[test]
fn drawings_differ_from_the_data() {
    for palette in Palette::ALL {
        let drawing = palette.color(ColorToken::Drawing);
        for token in [ColorToken::Up, ColorToken::Down, ColorToken::Line] {
            assert_ne!(
                drawing,
                palette.color(token),
                "{palette}: drawings and {token:?}"
            );
        }
    }
}

#[test]
fn a_selected_drawing_changes_colour() {
    for palette in Palette::ALL {
        assert_ne!(
            palette.color(ColorToken::Drawing),
            palette.color(ColorToken::DrawingSelected),
            "{palette}"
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
    for palette in Palette::ALL {
        for (fill, of) in fills {
            let (fill_color, color) = (palette.color(fill), palette.color(of));
            assert_eq!(
                Color {
                    a: 255,
                    ..fill_color
                },
                color,
                "{palette}: {fill:?} has the colour of {of:?}"
            );
            assert!(fill_color.a < 255, "{palette}: {fill:?} is see-through");
        }
    }
}

#[test]
fn the_color_blind_palette_avoids_red_and_green_for_up_and_down() {
    let palette = Palette::ColorBlind;
    assert_eq!(
        palette.color(ColorToken::Up),
        Color::rgb(0x00, 0x72, 0xb2),
        "blue"
    );
    assert_eq!(
        palette.color(ColorToken::Down),
        Color::rgb(0xd5, 0x5e, 0x00),
        "vermilion"
    );
    assert_eq!(
        palette.color(ColorToken::Background),
        Palette::Light.color(ColorToken::Background),
        "it is a light palette"
    );
}

#[test]
fn palettes_differ() {
    let backgrounds = Palette::ALL.map(|palette| palette.color(ColorToken::Background));
    assert_ne!(backgrounds[0], backgrounds[1], "light and dark backgrounds");
    assert_eq!(Palette::default(), Palette::Dark, "dark is the default");
    assert_eq!(
        Palette::Dark.color(ColorToken::Background),
        Color::rgb(0x13, 0x17, 0x22),
        "dark background"
    );
}

#[test]
fn names_find_their_tokens() {
    let mut names = Vec::new();
    for token in ColorToken::ALL {
        assert_eq!(
            ColorToken::from_name(token.name()),
            Some(token),
            "{token:?}"
        );
        assert!(token.name().starts_with("color."), "{token:?}");
        names.push(token.name());
    }
    for token in LengthToken::ALL {
        assert_eq!(
            LengthToken::from_name(token.name()),
            Some(token),
            "{token:?}"
        );
        names.push(token.name());
    }
    for token in MotionToken::ALL {
        assert_eq!(
            MotionToken::from_name(token.name()),
            Some(token),
            "{token:?}"
        );
        assert!(token.name().starts_with("motion."), "{token:?}");
        names.push(token.name());
    }
    for palette in Palette::ALL {
        assert_eq!(
            Palette::from_name(palette.name()),
            Some(palette),
            "{palette:?}"
        );
    }
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count, "names are unique");
    assert_eq!(ColorToken::from_name("color.nope"), None, "unknown colour");
    assert_eq!(
        LengthToken::from_name("color.up"),
        None,
        "a colour isn't a length"
    );
    assert_eq!(
        MotionToken::from_name("width.line"),
        None,
        "a length isn't a motion"
    );
    assert_eq!(Palette::from_name("sepia"), None, "unknown palette");
}

#[test]
fn defaults_fill_in_what_overrides_leave_out() {
    let theme = Theme::new(Palette::Light);
    assert_eq!(theme.length(LengthToken::LineWidth), 2.0_f32, "line width");
    assert_eq!(
        theme.length(LengthToken::ThinLineWidth),
        1.0_f32,
        "thin line"
    );
    assert_eq!(theme.length(LengthToken::TextSize), 12.0_f32, "text size");
    assert_eq!(theme.motion(MotionToken::Normal), 200, "normal motion");
    assert_eq!(
        theme.color(ColorToken::Up),
        Palette::Light.color(ColorToken::Up),
        "palette colour"
    );
    for token in LengthToken::ALL {
        assert!(token.default_pixels() > 0.0, "{token:?} has a length");
    }
    for token in MotionToken::ALL {
        assert!(token.default_millis() > 0, "{token:?} has a duration");
    }
}

#[test]
fn overrides_replace_the_palette() {
    let orange = Color::rgb(255, 152, 0);
    let mut theme = Theme::new(Palette::Dark);
    theme.overrides.colors.insert(ColorToken::Down, orange);
    theme.overrides.lengths.insert(LengthToken::LineWidth, 3.5);
    theme.overrides.motions.insert(MotionToken::Fast, 0);
    assert_eq!(theme.color(ColorToken::Down), orange, "colour");
    assert_eq!(theme.length(LengthToken::LineWidth), 3.5_f32, "length");
    assert_eq!(theme.motion(MotionToken::Fast), 0, "motion");
    assert_eq!(
        theme.color(ColorToken::Up),
        Palette::Dark.color(ColorToken::Up),
        "the rest is the palette's"
    );
}

#[test]
fn paints_and_lengths_resolve_through_the_theme() {
    let pink = Color::rgb(255, 0, 255);
    let theme = Theme::new(Palette::Light);
    assert_eq!(theme.paint(Paint::Color(pink)), pink, "a colour stays");
    assert_eq!(
        theme.paint(ColorToken::Text.into()),
        Palette::Light.color(ColorToken::Text),
        "a token resolves"
    );
    assert_eq!(theme.pixels(Length::Pixels(7.0)), 7.0_f32, "pixels stay");
    assert_eq!(
        theme.pixels(LengthToken::LargeTextSize.into()),
        16.0_f32,
        "a length token resolves"
    );
    assert_eq!(Paint::from(pink), Paint::Color(pink), "from a colour");
    assert_eq!(Length::from(3.0), Length::Pixels(3.0), "from pixels");
}

#[test]
fn a_chart_overrides_its_theme_without_changing_it() {
    let mut app = Theme::new(Palette::Light);
    app.overrides
        .colors
        .insert(ColorToken::Up, Color::rgb(1, 2, 3));
    app.overrides
        .colors
        .insert(ColorToken::Down, Color::rgb(4, 5, 6));
    let mut chart = Overrides::default();
    chart.colors.insert(ColorToken::Up, Color::rgb(7, 8, 9));
    chart.lengths.insert(LengthToken::LineWidth, 1.0);
    chart.motions.insert(MotionToken::Slow, 50);

    let themed = app.with(&chart);
    assert_eq!(
        themed.color(ColorToken::Up),
        Color::rgb(7, 8, 9),
        "the chart's wins"
    );
    assert_eq!(
        themed.color(ColorToken::Down),
        Color::rgb(4, 5, 6),
        "the app's stays"
    );
    assert_eq!(themed.length(LengthToken::LineWidth), 1.0_f32, "length");
    assert_eq!(themed.motion(MotionToken::Slow), 50, "motion");
    assert_eq!(themed.palette, Palette::Light, "palette");
    assert_eq!(
        app.color(ColorToken::Up),
        Color::rgb(1, 2, 3),
        "the app's theme is unchanged"
    );
}

#[test]
fn empty_overrides() {
    let mut color = Overrides::default();
    assert!(color.is_empty(), "default");
    color.colors.insert(ColorToken::Up, Color::rgb(0, 0, 0));
    let mut length = Overrides::default();
    length.lengths.insert(LengthToken::LineWidth, 1.0);
    let mut motion = Overrides::default();
    motion.motions.insert(MotionToken::Fast, 1);
    for (overrides, case) in [(color, "colour"), (length, "length"), (motion, "motion")] {
        assert!(!overrides.is_empty(), "{case}");
    }
}

const EXAMPLE: &str = "
# A dark theme with orange down candles.
base = \"dark\"

color.down = \"#FF9800\"
color.up-fill = \"#26a69a40\"
  width.line = 1.5
size.text = 13
motion.fast = 0
";

#[test]
fn a_theme_file_sets_its_palette_and_tokens() {
    let theme = Theme::parse(EXAMPLE).unwrap();
    assert_eq!(theme.palette, Palette::Dark, "palette");
    assert_eq!(
        theme.color(ColorToken::Down),
        Color::rgb(255, 152, 0),
        "upper-case hex"
    );
    assert_eq!(
        theme.color(ColorToken::UpFill),
        Color {
            r: 0x26,
            g: 0xa6,
            b: 0x9a,
            a: 0x40
        },
        "hex with alpha"
    );
    assert_eq!(
        theme.length(LengthToken::LineWidth),
        1.5_f32,
        "fractional length"
    );
    assert_eq!(
        theme.length(LengthToken::TextSize),
        13.0_f32,
        "whole length"
    );
    assert_eq!(theme.motion(MotionToken::Fast), 0, "motion");
    assert_eq!(theme.overrides.colors.len(), 2, "only the colours set");
}

#[test]
fn a_theme_file_without_base_starts_from_the_default_palette() {
    let theme = Theme::parse("color.up = \"#000000\"").unwrap();
    assert_eq!(theme.palette, Palette::default(), "palette");
    assert_eq!(theme.color(ColorToken::Up), Color::rgb(0, 0, 0), "token");
    assert_eq!(Theme::parse("").unwrap(), Theme::default(), "an empty file");
    let light = Theme::parse("color.up = \"#000000\"\nbase = \"light\"").unwrap();
    assert_eq!(light.palette, Palette::Light, "base after the tokens");
}

#[test]
fn files_write_what_they_read() {
    let mut theme = Theme::parse(EXAMPLE).unwrap();
    theme.overrides.lengths.insert(LengthToken::SmallSpace, 0.1);
    theme
        .overrides
        .colors
        .insert(ColorToken::Text, Color::rgb(0, 10, 255));
    let written = theme.to_string();
    assert_eq!(
        Theme::parse(&written),
        Ok(theme.clone()),
        "theme:\n{written}"
    );
    assert!(
        written.starts_with("base = \"dark\"\n"),
        "base first:\n{written}"
    );
    assert!(
        written.contains("color.text = \"#000aff\"\n"),
        "opaque hex:\n{written}"
    );
    assert!(
        written.contains("color.up-fill = \"#26a69a40\"\n"),
        "alpha:\n{written}"
    );
    assert!(written.contains("width.line = 1.5\n"), "length:\n{written}");
    assert!(written.contains("motion.fast = 0\n"), "motion:\n{written}");

    let overrides = theme.overrides;
    let written = overrides.to_string();
    assert_eq!(
        Overrides::parse(&written),
        Ok(overrides),
        "overrides:\n{written}"
    );
    assert!(!written.contains("base"), "no base:\n{written}");
}

/// Checks that `Theme::parse` refuses each text with the problem on the line given.
fn assert_refused(cases: &[(&str, usize, Problem)]) {
    for (text, line, problem) in cases {
        let error = FileError {
            line: *line,
            problem: problem.clone(),
        };
        assert_eq!(Theme::parse(text), Err(error), "{text}");
    }
}

#[test]
fn bad_colours_are_refused() {
    let values = [
        "\"#000\"",
        "#000000",
        "\"000000\"",
        "\"#00000g\"",
        "\"#0000000\"",
        "\"#ff\"\"",
        "oklch(0.5 0.1 20)",
        "\"oklch(0.5 0.1)\"",
        "\"oklch(0.5 0.1 20 0.5)\"",
        "\"oklch(0.5, 0.1, 20)\"",
        "\"oklch(0.5 0.1 20 /)\"",
        "\"oklch(0.5 0.1 20 / 1 / 1)\"",
        "\"oklch(0.5 0.1 20\"",
        "\"oklab(0.5 0.1 20)\"",
        "\"oklch(inf 0 0)\"",
        "\"oklch(0.5 NaN 0)\"",
        "\"oklch(0.5 0 inf)\"",
        "\"oklch(0.5 0 x%)\"",
        "\"oklch(inf% 0 0)\"",
        "\"oklch(none% 0 0)\"",
        "\"oklch(0.5 0 nonedeg)\"",
        "\"oklch(0.5 0 20de)\"",
        "\"oklch(0.5 0 deg)\"",
        "\"oklch(0.5 0 20dég)\"",
    ];
    for value in values {
        assert_refused(&[(
            &alloc::format!("color.up = {value}"),
            1,
            Problem::BadColor(value.to_owned()),
        )]);
    }
}

#[test]
fn theme_files_take_oklch_as_well_as_hex() {
    let red = Color::rgb(255, 0, 0);
    let cases = [
        ("oklch(0.62796 0.25768 29.234)", red, "numbers"),
        (
            "OKLCH(62.796% 64.42% 29.234deg)",
            red,
            "percentages and degrees",
        ),
        ("oklch( 0.62796  0.25768 29.234 )", red, "extra spaces"),
        ("oklch(0.62796 0.25768 389.234)", red, "a hue past 360"),
        ("oklch(0.62796 0.25768 -330.766)", red, "a negative hue"),
        (
            "oklch(0.62796 0.25768 29.234 / 0.5)",
            Color { a: 128, ..red },
            "opacity",
        ),
        (
            "oklch(0.62796 0.25768 29.234/25%)",
            Color { a: 64, ..red },
            "opacity as a percentage",
        ),
        ("oklch(1 0 0)", Color::rgb(255, 255, 255), "white"),
        (
            "oklch(0.62796 0.25768 29.234DEG)",
            red,
            "degrees in capitals",
        ),
        ("oklch(0.7 0.4 150)", Color::rgb(0, 190, 88), "outside sRGB"),
    ];
    for (value, color, case) in cases {
        let theme = Theme::parse(&alloc::format!("color.up = \"{value}\"")).unwrap();
        assert_eq!(theme.color(ColorToken::Up), color, "{case}");
        let written = theme.to_string();
        assert_eq!(
            Theme::parse(&written),
            Ok(theme),
            "{case} writes as hex:\n{written}"
        );
    }
    // Red's chroma above lies on the edge of sRGB, where too much chroma gives the same red.
    let up = |value: &str| {
        Theme::parse(&alloc::format!("color.up = \"{value}\""))
            .unwrap()
            .color(ColorToken::Up)
    };
    assert_eq!(
        up("oklch(50% 10% 200)"),
        up("oklch(0.5 0.04 200)"),
        "100% chroma is 0.4"
    );
}

#[test]
fn bad_lines_are_refused_with_their_number() {
    let repeated = |name: &str| Problem::Repeated(name.to_owned());
    let length = |value: &str| Problem::BadLength(value.to_owned());
    let palette = |value: &str| Problem::UnknownPalette(value.to_owned());
    let unknown = Problem::UnknownName("colour.up".to_owned());
    assert_refused(&[
        ("color.up", 1, Problem::NotAssignment),
        ("\n\ncolour.up = \"#000000\"", 3, unknown),
        (
            "color.up = \"#ff00ff\"\ncolor.up = \"#ff00ff\"",
            2,
            repeated("color.up"),
        ),
        ("width.line = -1", 1, length("-1")),
        ("width.line = inf", 1, length("inf")),
        ("width.line = NaN", 1, length("NaN")),
        ("width.line = 1\nwidth.line = 2", 2, repeated("width.line")),
        ("motion.fast = 1.5", 1, Problem::BadMotion("1.5".to_owned())),
        (
            "motion.fast = 1\nmotion.fast = 1",
            2,
            repeated("motion.fast"),
        ),
        ("base = \"sepia\"", 1, palette("\"sepia\"")),
        ("base = dark", 1, palette("dark")),
        ("base = \"dark\"\nbase = \"light\"", 2, repeated("base")),
    ]);
}

#[test]
fn problems_explain_themselves() {
    let cases = [
        (Problem::NotAssignment, "expected `name = value`"),
        (
            Problem::UnknownName("a.b".to_owned()),
            "no token is called `a.b`",
        ),
        (
            Problem::Repeated("color.up".to_owned()),
            "`color.up` is set twice",
        ),
        (Problem::BaseInOverrides, "overrides can't set `base`"),
        (
            Problem::UnknownPalette("sepia".to_owned()),
            "no palette is called `sepia`",
        ),
        (
            Problem::BadColor("red".to_owned()),
            "`red` isn't a colour such as \"#131722\"",
        ),
        (
            Problem::BadLength("-1".to_owned()),
            "`-1` isn't a number of pixels, at least 0",
        ),
        (
            Problem::BadMotion("1.5".to_owned()),
            "`1.5` isn't a whole number of milliseconds",
        ),
    ];
    for (problem, message) in cases {
        let error = FileError { line: 4, problem };
        assert_eq!(
            error.to_string(),
            alloc::format!("line 4: {message}"),
            "{error:?}"
        );
    }
}

#[test]
fn override_files_refuse_a_base() {
    let error = Overrides::parse("color.up = \"#000000\"\nbase = \"dark\"").unwrap_err();
    assert_eq!(
        error,
        FileError {
            line: 2,
            problem: Problem::BaseInOverrides
        },
        "error"
    );
    assert_eq!(
        error.to_string(),
        "line 2: overrides can't set `base`",
        "message"
    );
    assert_eq!(
        Overrides::parse("x"),
        Err(FileError {
            line: 1,
            problem: Problem::NotAssignment
        }),
        "bad line"
    );
    assert_eq!(
        Overrides::parse("width.thin = 0").map(|overrides| overrides.lengths),
        Ok([(LengthToken::ThinLineWidth, 0.0)].into()),
        "a length of 0"
    );
}

#[test]
fn any_oklch_part_may_be_none() {
    let red = Color::rgb(255, 0, 0);
    let cases = [
        ("oklch(1 none 120)", Color::rgb(255, 255, 255), "no chroma"),
        ("oklch(NONE 0 0)", Color::rgb(0, 0, 0), "no lightness"),
        (
            "oklch(0.62796 0.25768 none)",
            Color::from_oklch(crate::Oklch {
                lightness: 0.627_96,
                chroma: 0.257_68,
                hue: 0.0,
                alpha: 1.0,
            }),
            "no hue",
        ),
        (
            "oklch(0.62796 0.25768 29.234 / none)",
            Color { a: 0, ..red },
            "no opacity",
        ),
        ("oklch(0% 0 0)", Color::rgb(0, 0, 0), "black"),
    ];
    for (value, color, case) in cases {
        let theme = Theme::parse(&alloc::format!("color.up = \"{value}\"")).unwrap();
        assert_eq!(theme.color(ColorToken::Up), color, "{case}");
    }
}

#[test]
fn every_token_and_knob_finds_its_name_and_kind() {
    use super::{Kind, Knob, Token};
    let mut names = Vec::new();
    for token in Token::all() {
        assert_eq!(Token::from_name(token.name()), Some(token), "{token:?}");
        let (kind, prefix) = match token {
            Token::Knob(knob) => {
                assert_eq!(Knob::from_name(knob.name()), Some(knob), "{knob:?}");
                (knob.kind(), "knob.")
            }
            Token::Color(color) => {
                assert_eq!(Token::from(color), token, "{color:?}");
                (Kind::Color, "color.")
            }
            Token::Length(length) => {
                assert_eq!(Token::from(length), token, "{length:?}");
                (Kind::Length, "")
            }
            Token::Motion(motion) => {
                assert_eq!(Token::from(motion), token, "{motion:?}");
                (Kind::Duration, "motion.")
            }
        };
        assert_eq!(token.kind(), kind, "{token:?}");
        assert!(token.name().starts_with(prefix), "{token:?}");
        names.push(token.name());
    }
    assert_eq!(
        names.len(),
        45,
        "21 colours, 12 lengths, 3 durations and 9 knobs"
    );
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 45, "names are unique");
    assert_eq!(Token::from_name("knob.nope"), None, "unknown token");
    assert_eq!(Knob::from_name("color.up"), None, "a colour isn't a knob");
    assert_eq!(
        Token::from(Knob::Ink),
        Token::Knob(Knob::Ink),
        "from a knob"
    );
    let kinds = Knob::ALL.map(Knob::kind);
    let colors = kinds.iter().filter(|kind| **kind == Kind::Color).count();
    assert_eq!(colors, 2, "the canvas and the ink are colours: {kinds:?}");
    assert_eq!(Knob::Ink.kind(), Kind::Color, "the ink");
    assert_eq!(
        Knob::FillOpacity.kind(),
        Kind::Number,
        "the rest are numbers"
    );
}
