use achart_draw::Color;
use achart_draw::theme::{
    ColorToken, Knob, LengthToken, Mode, MotionToken, Problem, Reason, Token, Warning,
};

use super::{ThemeError, ThemeLayers, ThemeText, ThemeWarning, layer_of, message, token_of};

/// Layers named `a`, `b`, `c`, … with `texts`, bottom first.
fn read(texts: &[&str]) -> Result<ThemeLayers, ThemeError> {
    let names = ["a", "b", "c", "d"];
    let given: Vec<ThemeText<'_>> = names
        .iter()
        .zip(texts)
        .map(|(&name, &text)| ThemeText { name, text })
        .collect();
    ThemeLayers::read(&given)
}

const RED_UP: &str = "color.up = \"#ff0000\"";

#[test]
fn no_layers_draw_the_base_in_the_pages_mode() {
    let layers = ThemeLayers::default();
    for mode in Mode::ALL {
        let theme = layers.clone().into_theme(mode, false);
        assert_eq!(theme.mode(), mode, "{mode}");
        assert!(theme.layers().is_empty(), "{mode}: no layers");
    }
    assert_eq!(read(&[]), Ok(ThemeLayers::default()), "an empty stack");
}

#[test]
fn layers_go_on_the_base_bottom_first() {
    let layers = read(&[RED_UP, "color.up = \"#00ff00\""]).unwrap();
    let theme = layers.into_theme(Mode::Dark, false);
    let names: Vec<&str> = theme
        .layers()
        .iter()
        .map(|layer| layer.name.as_str())
        .collect();
    assert_eq!(names, ["a", "b"], "each layer by its name");
    assert_eq!(
        theme.color(ColorToken::Up),
        Color::rgb(0, 255, 0),
        "the top layer wins"
    );
}

#[test]
fn the_bottom_layers_base_picks_the_built_in_theme_under_the_stack() {
    let dark = read(&["base = \"dark\""])
        .unwrap()
        .into_theme(Mode::Light, false);
    assert_eq!(dark.mode(), Mode::Dark, "dark has one mode");
    let blind = read(&["base = \"color-blind\""])
        .unwrap()
        .into_theme(Mode::Dark, false);
    let names: Vec<&str> = blind
        .layers()
        .iter()
        .map(|layer| layer.name.as_str())
        .collect();
    assert_eq!(
        names.len(),
        2,
        "the color-blind layer and the page's: {names:?}"
    );
    assert_eq!(names.get(1), Some(&"a"), "the page's on top");
    assert_eq!(blind.mode(), Mode::Light, "color-blind is light");
}

#[test]
fn a_base_names_the_stacks_built_in_theme_or_a_layer_below() {
    let cases = [
        (
            vec!["base = \"default\"", "base = \"default\""],
            None,
            "the built-in theme",
        ),
        (
            vec!["base = \"dark\"", "base = \"dark\""],
            None,
            "dark under both",
        ),
        (vec![RED_UP, "base = \"a\""], None, "the layer below"),
        (
            vec![RED_UP, RED_UP, "base = \"a\""],
            None,
            "a layer further down",
        ),
        (
            vec!["base = \"stone\""],
            Some((0, "stone")),
            "the bottom layer names no built-in theme",
        ),
        (
            vec![RED_UP, "base = \"dark\""],
            Some((1, "dark")),
            "a built-in theme the stack doesn't lie on",
        ),
        (
            vec![RED_UP, "base = \"b\""],
            Some((1, "b")),
            "the layer itself",
        ),
        (
            vec![RED_UP, "base = \"c\"", RED_UP],
            Some((1, "c")),
            "a layer above",
        ),
    ];
    for (texts, refused, case) in cases {
        let expected = refused.map(|(layer, base)| ThemeError::Base {
            layer,
            base: base.to_owned(),
        });
        assert_eq!(read(&texts).err(), expected, "{case}");
    }
}

#[test]
fn the_topmost_layer_with_modes_fixes_the_mode() {
    let cases = [
        (vec!["modes = \"light\""], Mode::Light, "one layer"),
        (
            vec!["modes = \"light\"", "modes = \"dark\""],
            Mode::Dark,
            "the top one",
        ),
        (vec!["modes = \"dark\"", RED_UP], Mode::Dark, "one below"),
        (
            vec!["modes = \"light\"", "modes = \"light dark\""],
            Mode::Dark,
            "both on top leaves the page's mode",
        ),
        (
            vec!["base = \"light\"", "modes = \"light dark\""],
            Mode::Dark,
            "both above a built-in theme of one mode",
        ),
        (
            vec!["base = \"light\"", RED_UP],
            Mode::Light,
            "the built-in theme's one mode",
        ),
    ];
    for (texts, mode, case) in cases {
        let theme = read(&texts).unwrap().into_theme(Mode::Dark, false);
        assert_eq!(theme.mode(), mode, "{case}");
    }
}

#[test]
fn a_layer_that_isnt_a_theme_file_is_refused() {
    let refused = read(&[RED_UP, "color.up = ", RED_UP]).unwrap_err();
    let ThemeError::File { layer, error } = &refused else {
        panic!("{refused:?}");
    };
    assert_eq!(*layer, 1, "the second layer");
    assert_eq!(error.line, 1, "on its first line");
    assert!(
        refused.to_string().starts_with("theme layer 1 "),
        "{refused}"
    );
    let bad_base = "base = \"unknown\"";
    assert_eq!(
        read(&[bad_base, "base = \"other\""]).unwrap_err(),
        ThemeError::Base {
            layer: 0,
            base: "unknown".into(),
        }
    );
    let both = read(&[bad_base, "no equals sign"]).unwrap_err();
    assert!(matches!(both, ThemeError::File { layer: 1, .. }));
    let empty = read(&["no equals sign"]).unwrap_err();
    assert!(
        matches!(&empty, ThemeError::File { layer: 0, error } if matches!(error.problem, Problem::NotAssignment)),
        "{empty:?}"
    );
}

#[test]
fn reduced_motion_stops_every_duration() {
    let layers = read(&["knob.motion = 2"]).unwrap();
    let moving = layers.clone().into_theme(Mode::Dark, false);
    let still = layers.into_theme(Mode::Dark, true);
    for token in MotionToken::ALL {
        assert!(moving.motion(token) > 0, "{token:?} moves");
        assert_eq!(still.motion(token), 0, "{token:?} stops");
    }
    assert_eq!(
        still.layers().last().map(|layer| layer.name.as_str()),
        Some("Reduced motion"),
        "on top of the page's layers"
    );
}

#[test]
fn warnings_count_layers_in_the_pages_stack() {
    let layers = read(&["base = \"color-blind\"\ncolour.up = \"#ff0000\""]).unwrap();
    let under = layers.under;
    let theme = layers.into_theme(Mode::Light, false);
    assert_eq!(
        super::warnings(&theme, under),
        [ThemeWarning {
            layer: Some(0),
            token: None,
            message: "`colour.up` isn't a token, so it is skipped".to_owned(),
        }],
        "the page's first layer, above the built-in one"
    );
    let low = read(&["[dark]\ncolor.text = \"#202020\""]).unwrap();
    let under = low.under;
    let theme = low.into_theme(Mode::Dark, false);
    let warnings = super::warnings(&theme, under);
    let text = warnings
        .iter()
        .find(|warning| warning.token == Some(ColorToken::Text.into()))
        .unwrap_or_else(|| panic!("{warnings:?}"));
    assert_eq!(text.layer, None, "contrast is about two colours");
    assert!(
        text.message
            .starts_with("`color.text` on `color.background` has a contrast of "),
        "{}",
        text.message
    );
}

#[test]
#[expect(clippy::too_many_lines, reason = "one short case per kind of warning")]
fn each_warning_names_its_layer_token_and_problem() {
    let up = Token::Color(ColorToken::Up);
    let weight = Token::Knob(Knob::Weight);
    let width = Token::Length(LengthToken::LineWidth);
    let cases = [
        (
            Warning::Dropped {
                layer: 2,
                mode: Some(Mode::Light),
                token: up,
                reason: Reason::WrongKind,
            },
            Some(2),
            Some(up),
            "`color.up` in light mode is left out, so a value below is used: the kinds don't fit",
        ),
        (
            Warning::Dropped {
                layer: 1,
                mode: None,
                token: up,
                reason: Reason::Cycle,
            },
            Some(1),
            Some(up),
            "`color.up` is left out, so a value below is used: it refers back to itself",
        ),
        (
            Warning::BaseFailed {
                token: width,
                layer: 3,
                mode: None,
                set: weight,
                reason: Reason::NotFinite,
            },
            Some(3),
            Some(weight),
            "with `knob.weight` as set here, the base's value for `width.line` fails, so it takes \
             its own: the result isn't a finite number",
        ),
        (
            Warning::Unused {
                layer: 2,
                name: "plugin/a/x".into(),
            },
            Some(2),
            None,
            "`plugin/a/x` is unused because no loaded plugin declares it",
        ),
        (
            Warning::Skipped {
                layer: 0,
                name: "colour.up".to_owned(),
            },
            Some(0),
            None,
            "`colour.up` isn't a token, so it is skipped",
        ),
        (
            Warning::BadValue {
                layer: 4,
                token: up,
                value: "red".to_owned(),
            },
            Some(4),
            Some(up),
            "`red` isn't a value for `color.up`, so it is skipped",
        ),
        (
            Warning::Renamed {
                layer: 5,
                old: "color.surface".to_owned(),
                new: Token::Color(ColorToken::Surface1),
            },
            Some(5),
            Some(Token::Color(ColorToken::Surface1)),
            "`color.surface` is the old name of `color.surface-1`",
        ),
        (
            Warning::FlatLadder { step: 2 },
            None,
            None,
            "surface step 2 lies too close to the step below it for a panel on it to show",
        ),
        (
            Warning::MarksTooClose { layer: Some(6) },
            Some(6),
            None,
            "`color.live` and `color.paper` lie too close to each other or to another colour",
        ),
        (
            Warning::MarksTooClose { layer: None },
            None,
            None,
            "`color.live` and `color.paper` lie too close to each other or to another colour",
        ),
        (
            Warning::LowContrast {
                front: ColorToken::Text,
                back: ColorToken::Background,
                step: 0,
                ratio: 3.256,
                minimum: 4.5,
            },
            None,
            Some(ColorToken::Text.into()),
            "`color.text` on `color.background` has a contrast of 3.26, under the 4.5 that WCAG \
             AA asks for",
        ),
    ];
    for (warning, layer, token, text) in cases {
        assert_eq!(layer_of(&warning), layer, "layer of {warning:?}");
        assert_eq!(token_of(&warning), token, "token of {warning:?}");
        assert_eq!(message(&warning), text, "message of {warning:?}");
    }
}

#[test]
fn errors_say_which_layer() {
    let base = ThemeError::Base {
        layer: 2,
        base: "stone".to_owned(),
    };
    assert_eq!(
        base.to_string(),
        "theme layer 2 builds on `stone`, which is neither the built-in theme the stack lies on \
         nor a layer below it",
        "a base"
    );
}
