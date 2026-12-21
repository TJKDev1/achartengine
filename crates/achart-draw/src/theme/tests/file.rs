use alloc::borrow::ToOwned;
use alloc::string::ToString;

use super::super::{
    ColorToken, FileError, Knob, LengthToken, Mode, Modes, MotionToken, Problem, ThemeFile, Token,
    Value, ValueError, Warning,
};
use super::{hex, layer};
use crate::Color;

const STONE: &str = "
# Stone: warm greys, rounder panels.
base = \"default\"
knob.roundness = 1.25
color.handle-fill = \"{color.surface-1}\"
  width.line = \"2 * {knob.weight}\"

[light]
knob.canvas = \"#f5f2ec\"
knob.ink = \"#2a2620\"
color.handle-fill = \"#FFFFFF\"

[ dark ]
knob.canvas = \"oklch(0.22 0.01 75)\"
knob.ink = \"#ede7dc\"
";

fn parse(text: &str) -> Result<ThemeFile, FileError> {
    ThemeFile::parse("file", text)
}

fn value(text: &str) -> Value {
    Value::parse(text).unwrap()
}

#[test]
fn a_theme_file_sets_values_for_both_modes_and_for_each() {
    let file = parse(STONE).unwrap();
    assert_eq!(file.base.as_deref(), Some("default"), "base");
    assert_eq!(file.modes, None, "modes");
    assert_eq!(file.layer.name, "file", "the layer's name");
    let roundness = Token::Knob(Knob::Roundness);
    let handle = Token::Color(ColorToken::HandleFill);
    let canvas = Token::Knob(Knob::Canvas);
    assert_eq!(
        file.layer.values.get(&roundness),
        Some(&value("1.25")),
        "a number"
    );
    assert_eq!(
        file.layer.values.get(&handle),
        Some(&value("{color.surface-1}")),
        "a reference"
    );
    assert_eq!(file.layer.values.len(), 3, "the values for both");
    assert_eq!(
        file.layer.light.get(&handle),
        Some(&value("#FFFFFF")),
        "a section may set a name the first part set"
    );
    assert_eq!(
        file.layer.dark.get(&canvas),
        Some(&value("oklch(0.22 0.01 75)")),
        "oklch"
    );
    assert_eq!(file.layer.light.len(), 3, "light");
    assert_eq!(file.layer.dark.len(), 2, "dark");

    let light = file.theme(Mode::Light).unwrap();
    assert_eq!(
        light.color(ColorToken::Background),
        hex(0xf5_f2_ec),
        "canvas"
    );
    assert_eq!(
        light.color(ColorToken::HandleFill),
        hex(0xff_ff_ff),
        "light handle"
    );
    assert_eq!(light.length(LengthToken::SmallRadius), 2.5, "roundness");
    let dark = file.theme(Mode::Dark).unwrap();
    assert_eq!(dark.color(ColorToken::Text), hex(0xed_e7_dc), "ink");
    assert_eq!(
        dark.color(ColorToken::HandleFill),
        dark.color(ColorToken::Surface1),
        "dark handle"
    );
}

#[test]
fn the_old_bases_read_as_before() {
    let cases = [
        ("light", Mode::Light, 0xff_ff_ff, 0x08_80_6f),
        ("dark", Mode::Dark, 0x13_17_22, 0x26_a6_9a),
        ("color-blind", Mode::Light, 0xff_ff_ff, 0x00_72_b2),
    ];
    for (base, mode, background, up) in cases {
        let text = alloc::format!("base = \"{base}\"\ncolor.down = \"#ff9800\"");
        let file = parse(&text).unwrap();
        for picked in Mode::ALL {
            let theme = file.theme(picked).unwrap();
            assert_eq!(theme.mode(), mode, "{base} picked {picked}");
            assert_eq!(
                theme.color(ColorToken::Background),
                hex(background),
                "{base}"
            );
            assert_eq!(theme.color(ColorToken::Up), hex(up), "{base}");
            assert_eq!(theme.color(ColorToken::Down), hex(0xff_98_00), "{base}");
        }
    }
    let without = parse("color.up = \"#000000\"").unwrap();
    assert_eq!(without.base, None, "no base");
    for mode in Mode::ALL {
        let theme = without.theme(mode).unwrap();
        assert_eq!(theme.mode(), mode, "default has both modes");
        assert_eq!(theme.layers().len(), 1, "on the base alone");
    }
    let named = parse("base = \"stone\"").unwrap();
    assert_eq!(named.theme(Mode::Dark), None, "the host loads other themes");
}

#[test]
fn modes_fix_the_mode_a_theme_shows_in() {
    let cases = [
        ("modes = \"dark\"", Mode::Light, Mode::Dark),
        ("modes = \"light\"", Mode::Dark, Mode::Light),
        (
            "modes = \"light dark\"\nbase = \"dark\"",
            Mode::Light,
            Mode::Light,
        ),
        ("base = \"dark\"", Mode::Light, Mode::Dark),
    ];
    for (text, picked, mode) in cases {
        let theme = parse(text).unwrap().theme(picked).unwrap();
        assert_eq!(theme.mode(), mode, "{text}");
    }
    for modes in Modes::ALL {
        assert_eq!(Modes::from_name(modes.name()), Some(modes), "{modes:?}");
    }
    assert_eq!(Modes::from_name("dark light"), None, "one spelling");
}

#[test]
fn unknown_names_are_skipped_and_listed() {
    let text = "color.up = \"#000000\"\ncolour.up = \"#ffffff\"\n\"plugin/achart.rsi/overbought\" = \"#e8805c\"\n[dark]\nknob.shadow = 2";
    let file = parse(text).unwrap();
    assert_eq!(file.layer.skipped, ["colour.up", "knob.shadow"], "skipped");
    let theme = file.theme(Mode::Dark).unwrap();
    let skipped: alloc::vec::Vec<_> = theme
        .warnings()
        .iter()
        .filter_map(|warning| {
            let Warning::Skipped { layer, name } = warning else {
                return None;
            };
            Some((*layer, name.as_str()))
        })
        .collect();
    assert_eq!(skipped, [(0, "colour.up"), (0, "knob.shadow")], "warnings");
    assert_eq!(theme.color(ColorToken::Up), hex(0), "the rest loads");
}

#[test]
fn a_plugin_override_alone_writes_only_its_mode() {
    for mode in Mode::ALL {
        let text = alloc::format!("[{mode}]\n\"plugin/a/x\" = \"#e8805c\"\n");
        let file = parse(&text).unwrap();
        let written = file.to_string();
        assert_eq!(written.trim_start(), text);
        assert_eq!(parse(&written).unwrap(), file);
    }
}

#[test]
fn unused_plugin_overrides_survive_edits_without_resolving() {
    let name = "plugin/achart.rsi/overbought";
    let mut file = parse(concat!(
        "\"plugin/achart.rsi/overbought\" = \"#e8805c\" # warm\n",
        "[light]\n\"plugin/achart.rsi/overbought\" = 2\n",
        "[dark]\n\"plugin/achart.rsi/overbought\" = \"alpha({color.down}, 0.5)\"\n",
    ))
    .unwrap();
    assert!(!file.layer.is_empty());
    assert!(file.layer.skipped.is_empty());
    for (mode, text) in [
        (None, "#e8805c"),
        (Some(Mode::Light), "2"),
        (Some(Mode::Dark), "alpha({color.down}, 0.5)"),
    ] {
        assert_eq!(
            file.layer
                .plugin_values
                .iter()
                .find_map(|((key, section), value)| {
                    (key == name && *section == mode).then_some(value)
                }),
            Some(&value(text))
        );
    }
    file.layer
        .set(ColorToken::Up, value("{plugin/achart.rsi/overbought}"));
    assert_eq!(parse(&file.to_string()).unwrap(), file);
    let theme = super::super::Theme::new(Mode::Dark)
        .with(layer("under", &[]))
        .with(file.layer);
    assert_eq!(
        theme
            .warnings()
            .iter()
            .filter(|w| matches!(w, Warning::Unused { .. }))
            .count(),
        1
    );
    assert!(theme.warnings().contains(&Warning::Unused {
        layer: 1,
        name: name.into()
    }));
    assert!(theme.warnings().contains(&Warning::Dropped {
        layer: 1,
        mode: None,
        token: ColorToken::Up.into(),
        reason: super::super::Reason::UnknownToken(name.into()),
    }));
}

#[test]
fn plugin_values_replace_one_section_and_keep_name_order() {
    let mut layer = layer("test", &[]);
    let key = ("plugin/b/x".into(), None);
    let other = ("plugin/a/x".into(), Some(Mode::Dark));
    let both = ("plugin/a/x".into(), None);
    let values = &mut layer.plugin_values;
    assert_eq!(values.insert(key.clone(), value("1")), None);
    assert_eq!(values.insert(other.clone(), value("2")), None);
    assert_eq!(values.insert(both.clone(), value("3")), None);
    assert_eq!(values.insert(other.clone(), value("4")), Some(value("2")));
    let map = values
        .iter()
        .cloned()
        .collect::<alloc::collections::BTreeMap<_, _>>();
    assert_eq!(*values, super::super::PluginValues::from(map));
    assert_eq!(
        values.iter().cloned().collect::<alloc::vec::Vec<_>>(),
        [
            (both.clone(), value("3")),
            (other, value("4")),
            (key, value("1"))
        ]
    );
    values.retain(|name, mode| name == "plugin/a/x" && mode.is_none());
    assert_eq!(values.iter().count(), 1);
    assert_eq!(values.iter().next(), Some(&(both, value("3"))));
}

#[test]
fn plugin_overrides_note_old_engine_names_in_references() {
    let file = parse("\"plugin/a/x\" = \"{color.surface}\"").unwrap();
    assert_eq!(file.layer.renamed, ["color.surface"]);
}

#[test]
fn plugin_names_need_quotes_and_two_plugin_ids() {
    let longest = "a".repeat(64);
    for id in ["a", "a0_z-9.x", &longest] {
        assert!(
            super::super::is_plugin_token(&alloc::format!("plugin/{id}/{id}")),
            "{id}"
        );
    }
    for id in ["", "A", "é", "a/b", "a b", "a:", &"a".repeat(65)] {
        for name in [
            alloc::format!("plugin/{id}/x"),
            alloc::format!("plugin/x/{id}"),
        ] {
            let file = parse(&alloc::format!("\"{name}\" = 1")).unwrap();
            assert_eq!(file.layer.skipped, [name]);
        }
    }
    let file = parse("plugin/a/x = 2\n\"plugin/a\" = 1").unwrap();
    assert_eq!(file.layer.skipped, ["plugin/a/x", "plugin/a"]);
    let key = "\"plugin/a/x\"";
    assert_eq!(
        parse(&alloc::format!("{key} = 1\n{key} = 2")).unwrap_err(),
        FileError {
            line: 2,
            problem: Problem::Repeated("plugin/a/x".into())
        }
    );
    assert!(matches!(
        parse("\"plugin/a/x\" = #ff0000").unwrap_err().problem,
        Problem::NeedsQuotes(_)
    ));
    assert!(matches!(
        parse("\"plugin/a/x\" = \"mix(\"").unwrap_err().problem,
        Problem::BadValue(..)
    ));
    let long = "1".repeat(Value::MAX_LENGTH + 1);
    assert!(matches!(
        parse(&alloc::format!("{key} = \"{long}\""))
            .unwrap_err()
            .problem,
        Problem::BadValue(_, ValueError::TooLong(_))
    ));
}

#[test]
fn the_warning_limit_does_not_truncate_plugin_overrides() {
    use core::fmt::Write as _;
    let mut text = alloc::string::String::new();
    for n in 0..=ThemeFile::MAX_NOTED {
        writeln!(text, "\"plugin/a/t{n}\" = 1").unwrap();
    }
    let file = parse(&text).unwrap();
    assert_eq!(
        file.layer.plugin_values.iter().count(),
        ThemeFile::MAX_NOTED + 1
    );
    assert_eq!(parse(&file.to_string()).unwrap(), file);
    let theme = file.theme(Mode::Light).unwrap().with(file.layer);
    assert_eq!(
        theme
            .warnings()
            .iter()
            .filter(|w| matches!(w, Warning::Unused { .. }))
            .count(),
        2 * ThemeFile::MAX_NOTED
    );
}

#[test]
fn a_name_is_skipped_once_and_at_most_100_are_kept() {
    let file = parse("knob.shadow = 1\nknob.shadow = 2\n[dark]\nknob.shadow = 3").unwrap();
    assert_eq!(file.layer.skipped, ["knob.shadow"], "once");
    let names = |count: usize| {
        (0..count).fold(alloc::string::String::new(), |mut text, n| {
            text.push_str("unknown.n");
            text.push_str(&n.to_string());
            text.push_str(" = 1\n");
            text
        })
    };
    let hundred = parse(&names(ThemeFile::MAX_NOTED)).unwrap();
    assert_eq!(hundred.layer.skipped.len(), 100, "all 100");
    assert_eq!(
        hundred
            .layer
            .skipped
            .last()
            .map(alloc::string::String::as_str),
        Some("unknown.n99"),
        "the last"
    );
    let more = parse(&names(ThemeFile::MAX_NOTED + 1)).unwrap();
    assert_eq!(more.layer.skipped, hundred.layer.skipped, "the first 100");
}

#[test]
fn files_are_at_most_64_kib() {
    assert_eq!(ThemeFile::MAX_SIZE, 65_536, "64 KiB");
    let longest = "#".repeat(ThemeFile::MAX_SIZE);
    assert_eq!(
        parse(&longest),
        Ok(ThemeFile {
            layer: layer("file", &[]),
            ..ThemeFile::default()
        }),
        "fits"
    );
    let error = parse(&"#".repeat(ThemeFile::MAX_SIZE + 1)).unwrap_err();
    assert_eq!(
        error,
        FileError {
            line: 0,
            problem: Problem::TooLarge(65_537),
        },
        "a byte more"
    );
    assert_eq!(
        error.to_string(),
        "the file is 65537 bytes long, more than 65536",
        "no line"
    );
}

#[test]
fn comments_may_follow_a_value_or_a_section() {
    let text = "base = \"dark\" # the old dark\nmodes = \"dark\"# one\nknob.weight = 1.5 # thicker\ncolor.up = \"#00ff00\" # green\nknob.density = 2# tight\n[dark] # night\ncolor.down = \"#ff0000\"#red";
    let file = parse(text).unwrap();
    assert_eq!(file.base.as_deref(), Some("dark"), "base");
    assert_eq!(file.modes, Some(Modes::Dark), "modes");
    let both = &file.layer.values;
    assert_eq!(
        both.get(&Token::Knob(Knob::Weight)),
        Some(&value("1.5")),
        "a number"
    );
    assert_eq!(
        both.get(&Token::Knob(Knob::Density)),
        Some(&value("2")),
        "a number right before the comment"
    );
    assert_eq!(
        both.get(&Token::Color(ColorToken::Up)),
        Some(&value("#00ff00")),
        "in quotes"
    );
    assert_eq!(
        file.layer.dark.get(&Token::Color(ColorToken::Down)),
        Some(&value("#ff0000")),
        "after a section"
    );
    assert_refused(&[
        (
            "color.up = \"#00ff00\" green",
            1,
            Problem::NeedsQuotes("\"#00ff00\" green".to_owned()),
        ),
        (
            "color.up = #00ff00 # green",
            1,
            Problem::NeedsQuotes("#00ff00 # green".to_owned()),
        ),
        (
            "[dark] night",
            1,
            Problem::UnknownSection("[dark] night".to_owned()),
        ),
    ]);
}

#[test]
fn values_are_checked_when_the_theme_resolves() {
    let file = parse("width.line = \"#000000\"\ncolor.up = \"{color.nope}\"").unwrap();
    assert_eq!(file.layer.values.len(), 2, "both parse");
    let theme = file.theme(Mode::Light).unwrap();
    assert_eq!(
        theme.length(LengthToken::LineWidth),
        2.0,
        "the base's width"
    );
}

#[test]
fn files_write_what_they_read() {
    let mut file = parse(STONE).unwrap();
    file.modes = Some(Modes::Both);
    file.layer.set(
        Token::Length(LengthToken::SmallSpace),
        Value::try_from(0.1).unwrap(),
    );
    file.layer
        .set(Token::Color(ColorToken::Text), Color::rgb(0, 10, 255));
    file.layer
        .set_for(Mode::Dark, Token::Motion(MotionToken::Fast), value("0"));
    let written = file.to_string();
    assert_eq!(parse(&written), Ok(file.clone()), "theme:\n{written}");
    let expected = [
        "base = \"default\"\n",
        "modes = \"light dark\"\n",
        "color.text = \"#000aff\"\n",
        "space.small = 0.1\n",
        "width.line = \"2 * {knob.weight}\"\n",
        "\n[light]\n",
        "\n[dark]\n",
        "motion.fast = 0\n",
    ];
    for line in expected {
        assert!(written.contains(line), "{line:?} in:\n{written}");
    }
    let light = written.find("[light]").unwrap();
    let dark = written.find("[dark]").unwrap();
    assert!(light < dark, "light first:\n{written}");
    assert!(
        written.starts_with("base = \"default\"\nmodes"),
        "base and modes first:\n{written}"
    );

    let plain = parse("color.up = \"#000000\"").unwrap();
    assert_eq!(plain.to_string(), "color.up = \"#000000\"\n", "no sections");
    let empty = ThemeFile::default();
    assert_eq!(empty.to_string(), "", "an empty file");
}

/// Checks that `ThemeFile::parse` refuses each text with the problem on the line given.
fn assert_refused(cases: &[(&str, usize, Problem)]) {
    for (text, line, problem) in cases {
        let error = FileError {
            line: *line,
            problem: problem.clone(),
        };
        assert_eq!(parse(text), Err(error), "{text}");
    }
}

#[test]
fn bad_lines_are_refused_with_their_number() {
    let repeated = |name: &str| Problem::Repeated(name.to_owned());
    assert_refused(&[
        ("color.up", 1, Problem::NotAssignment),
        (
            "color.up = \"#ff00ff\"\ncolor.up = \"#ff00ff\"",
            2,
            repeated("color.up"),
        ),
        (
            "[dark]\ncolor.up = \"#ff00ff\"\n\ncolor.up = \"#ff00ff\"",
            4,
            repeated("color.up"),
        ),
        ("[dark]\n[dark]", 2, repeated("[dark]")),
        ("[light]\n[ light ]", 2, repeated("[ light ]")),
    ]);
}

#[test]
fn bad_sections_and_settings_are_refused() {
    assert_refused(&[
        ("[sepia]", 1, Problem::UnknownSection("[sepia]".to_owned())),
        ("[dark", 1, Problem::UnknownSection("[dark".to_owned())),
        (
            "[light]\nbase = \"dark\"",
            2,
            Problem::InSection("base".to_owned()),
        ),
        (
            "[dark]\nmodes = \"dark\"",
            2,
            Problem::InSection("modes".to_owned()),
        ),
        ("base = dark", 1, Problem::BadBase("dark".to_owned())),
        (
            "base = \"dark\"\nbase = \"light\"",
            2,
            Problem::Repeated("base".to_owned()),
        ),
        (
            "modes = \"sepia\"",
            1,
            Problem::BadModes("\"sepia\"".to_owned()),
        ),
        ("modes = dark", 1, Problem::BadModes("dark".to_owned())),
        (
            "modes = \"dark\"\nmodes = \"dark\"",
            2,
            Problem::Repeated("modes".to_owned()),
        ),
    ]);
}

#[test]
fn bad_values_are_refused_with_their_line() {
    let bad_value = |text: &str, error: ValueError| Problem::BadValue(text.to_owned(), error);
    assert_refused(&[
        (
            "color.up = #000000",
            1,
            Problem::NeedsQuotes("#000000".to_owned()),
        ),
        (
            "width.line = inf",
            1,
            Problem::NeedsQuotes("inf".to_owned()),
        ),
        (
            "width.line = 1px",
            1,
            Problem::NeedsQuotes("1px".to_owned()),
        ),
        (
            "color.up = \"#000\"",
            1,
            bad_value("\"#000\"", ValueError::BadColor("#000".to_owned())),
        ),
        (
            "color.up = \"\"\"",
            1,
            bad_value("\"\"\"", ValueError::Unexpected(0)),
        ),
    ]);
}

#[test]
fn problems_explain_themselves() {
    let cases = [
        (Problem::NotAssignment, "expected `name = value`"),
        (
            Problem::UnknownSection("[x]".to_owned()),
            "`[x]` isn't a section; they are [light] and [dark]",
        ),
        (
            Problem::Repeated("color.up".to_owned()),
            "`color.up` is set twice",
        ),
        (
            Problem::InSection("base".to_owned()),
            "`base` goes before the first section",
        ),
        (
            Problem::BadBase("dark".to_owned()),
            "`dark` isn't a theme name in quotes",
        ),
        (
            Problem::BadModes("x".to_owned()),
            "`x` isn't \"light\", \"dark\" or \"light dark\"",
        ),
        (
            Problem::NeedsQuotes("#000000".to_owned()),
            "`#000000` needs quotes",
        ),
        (
            Problem::BadValue("\"#000\"".to_owned(), ValueError::UnexpectedEnd),
            "`\"#000\"`: the value ends early",
        ),
        (
            Problem::TooLarge(70_000),
            "the file is 70000 bytes long, more than 65536",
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
            "a percentage",
        ),
        ("oklch(1 0 0)", Color::rgb(255, 255, 255), "white"),
        ("oklch(1 none 120)", Color::rgb(255, 255, 255), "no chroma"),
        ("oklch(NONE 0 0)", Color::rgb(0, 0, 0), "no lightness"),
        (
            "oklch(0.62796 0.25768 29.234 / none)",
            Color { a: 0, ..red },
            "no opacity",
        ),
        ("oklch(0.7 0.4 150)", Color::rgb(0, 190, 88), "outside sRGB"),
    ];
    for (text, color, case) in cases {
        let file = parse(&alloc::format!("color.up = \"{text}\"")).unwrap();
        let theme = file.theme(Mode::Light).unwrap();
        assert_eq!(theme.color(ColorToken::Up), color, "{case}");
        assert!(
            file.to_string().contains(text.trim()),
            "{case} keeps its form"
        );
    }
    let up = |text: &str| {
        let file = parse(&alloc::format!("color.up = \"{text}\"")).unwrap();
        file.theme(Mode::Light).unwrap().color(ColorToken::Up)
    };
    // Red's chroma above lies on the edge of sRGB, where too much chroma gives the same red.
    assert_eq!(
        up("oklch(50% 10% 200)"),
        up("oklch(0.5 0.04 200)"),
        "100% chroma is 0.4"
    );
}
