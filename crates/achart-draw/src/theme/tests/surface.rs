//! The ladder of surfaces, `{surface}`, and tokens' old names (ADR 0061).

use alloc::borrow::ToOwned;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::super::contrast::{distance, over, too_close};
use super::super::{
    ColorToken, Kind, Knob, Layer, LengthToken, Mode, Reason, Theme, ThemeFile, Token, Value,
    Warning,
};
use super::{dropped, dropped_warning, layer};
use crate::{Color, Oklab, Paint};

const GRID: Token = Token::Color(ColorToken::Grid);
const CROSSHAIR: Token = Token::Color(ColorToken::Crosshair);
const SURFACE_1: Token = Token::Color(ColorToken::Surface1);
const SURFACE_2: Token = Token::Color(ColorToken::Surface2);
const TEXT: Token = Token::Color(ColorToken::Text);

fn surface(theme: &Theme, step: u8) -> Color {
    theme.color(ColorToken::surface(step))
}

#[test]
fn the_ladder_climbs_from_the_background() {
    assert_eq!(ColorToken::surface(0), ColorToken::Background, "step 0");
    assert_eq!(ColorToken::surface(4), ColorToken::Surface4, "step 4");
    assert_eq!(
        ColorToken::surface(u8::MAX),
        ColorToken::Surface4,
        "past step 4"
    );
    let ladder: Vec<ColorToken> = ColorToken::ALL
        .into_iter()
        .filter(|token| token.is_surface())
        .collect();
    let steps: Vec<ColorToken> = (0..=4).map(ColorToken::surface).collect();
    assert_eq!(ladder, steps, "the background and the four surfaces");
    for mode in Mode::ALL {
        let theme = Theme::new(mode);
        let canvas = surface(&theme, 0).to_oklab().lightness;
        let ink = theme.color(ColorToken::Text).to_oklab().lightness;
        let toward_ink: Vec<f64> = (0..=4)
            .map(|step| (surface(&theme, step).to_oklab().lightness - canvas) * (ink - canvas))
            .collect();
        // In light mode the ladder starts again at step 2, the raised panels'.
        let start = match mode {
            Mode::Light => 2,
            Mode::Dark => 0,
        };
        let (docked, raised) = toward_ink.split_at(start);
        for run in [docked, raised] {
            assert!(
                run.windows(2).all(|pair| pair.first() < pair.last()),
                "{mode}: each step moves toward the ink: {toward_ink:?}"
            );
        }
    }
}

/// The base in `mode` with a canvas and an ink of its own.
fn on_canvas(mode: Mode, canvas: &str, ink: &str) -> Theme {
    let knobs = [
        (Token::Knob(Knob::Canvas), canvas),
        (Token::Knob(Knob::Ink), ink),
    ];
    Theme::from_layers(mode, vec![layer("canvas", &knobs)])
}

#[test]
fn floating_panels_are_white_in_light_mode_and_lighter_than_docked_ones_in_dark_mode() {
    let light = on_canvas(Mode::Light, "#f3f9fa", "#121718");
    let raised = surface(&light, Theme::RAISED_STEP);
    assert_eq!(raised, Color::rgb(255, 255, 255));
    let dark = Theme::new(Mode::Dark);
    let (docked, raised) = (surface(&dark, 1), surface(&dark, Theme::RAISED_STEP));
    assert!(raised.r > docked.r, "{raised:?} over {docked:?}");
}

#[test]
fn tracks_and_selected_rows_are_darker_than_any_light_surface() {
    let light = Theme::new(Mode::Light);
    for token in [ColorToken::Track, ColorToken::SelectedRow] {
        for step in 0..=Theme::TOP_STEP {
            let ground = surface(&light, step);
            let shown = over(light.color(token), ground);
            assert!(
                shown.r < ground.r && ground.contrast(shown) > 1.1,
                "{token:?} doesn't stand out on step {step}"
            );
        }
    }
}

#[test]
fn a_dark_canvas_in_light_mode_keeps_text_and_outlines_readable() {
    let night = on_canvas(Mode::Light, "#101418", "#e6e6e6");
    let failing = night.warnings().iter().filter(|warning| {
        matches!(
            warning,
            Warning::LowContrast {
                front: ColorToken::Text | ColorToken::PaletteText | ColorToken::Border,
                ..
            }
        )
    });
    assert_eq!(failing.count(), 0, "{:?}", night.warnings());
}

#[test]
fn surface_references_follow_the_step_drawn_on() {
    let raised = layer(
        "raised",
        &[(GRID, "{surface+1}"), (CROSSHAIR, "{color.grid}")],
    );
    let theme = Theme::from_layers(Mode::Dark, vec![raised]);
    assert_eq!(dropped(&theme), [], "nothing dropped");
    for step in 0..=Theme::TOP_STEP {
        let above = surface(&theme, step + 1);
        assert_eq!(theme.paint(GRID_PAINT, step), above, "step {step}");
        assert_eq!(
            theme.paint(CROSSHAIR_PAINT, step),
            above,
            "step {step}, through a reference"
        );
    }
    let top = surface(&theme, 4);
    assert_eq!(
        theme.paint(GRID_PAINT, u8::MAX),
        top,
        "higher steps count as the top"
    );
    assert_eq!(
        theme.color(ColorToken::Grid),
        surface(&theme, 1),
        "outside, step 0"
    );
    assert_eq!(
        theme.paint(Paint::Raised(ColorToken::Grid, 1), 1),
        surface(&theme, 3),
        "raised one step from step 1"
    );
    assert_eq!(
        theme.paint(Paint::Raised(ColorToken::Grid, u8::MAX), u8::MAX),
        top,
        "raised past the top"
    );
    let below = layer("below", &[(GRID, "{surface}")]);
    let theme = Theme::from_layers(Mode::Dark, vec![below]);
    let grid = |raise, step| theme.paint(Paint::Raised(ColorToken::Grid, raise), step);
    assert_eq!(grid(1, 3), top, "on a selected row of step 3");
    assert_eq!(grid(1, u8::MAX), top, "a list's own step stops at 3");
    assert_eq!(grid(0, 4), surface(&theme, 3), "so nothing is drawn on 4");
    // A colour written without `{surface}` is the same on every step.
    let text = theme.color(ColorToken::Text);
    for step in 0..=u8::MAX {
        assert_eq!(
            theme.paint(ColorToken::Text.into(), step),
            text,
            "step {step}"
        );
        assert_eq!(
            theme.paint(Paint::Raised(ColorToken::Text, step), 1),
            text,
            "raised {step}"
        );
    }
}

const GRID_PAINT: Paint = Paint::Token(ColorToken::Grid);
const CROSSHAIR_PAINT: Paint = Paint::Token(ColorToken::Crosshair);

#[test]
fn surface_relative_values_pass_through_below() {
    let lower = layer("lower", &[(GRID, "{surface}")]);
    let upper = layer("upper", &[(GRID, "mix(below({color.grid}), #ff0000, 0)")]);
    let theme = Theme::from_layers(Mode::Light, vec![lower, upper]);
    for step in 0..=Theme::TOP_STEP {
        assert_eq!(
            theme.paint(GRID_PAINT, step),
            surface(&theme, step),
            "step {step}"
        );
    }
}

#[test]
fn a_surface_paint_is_a_step_of_the_ladder() {
    let theme = Theme::new(Mode::Light);
    let cases = [
        (0, 0, 0),
        (0, 2, 2),
        (1, 2, 3),
        (4, 0, 3),
        (u8::MAX, u8::MAX, 3),
    ];
    for (raise, step, expected) in cases {
        assert_eq!(
            theme.paint(Paint::Surface(raise), step),
            surface(&theme, expected),
            "{raise} above step {step}"
        );
    }
}

#[test]
fn only_surface_names_read_the_ladder() {
    let cases = [
        ("{surface+5}", "surface+5"),
        ("{surface + 1}", "surface + 1"),
        ("{surface+}", "surface+"),
        ("{surfaces}", "surfaces"),
        ("below({surface})", "surface"),
    ];
    for (text, name) in cases {
        let theme = Theme::from_layers(Mode::Dark, vec![layer("odd", &[(GRID, text)])]);
        assert_eq!(
            dropped(&theme),
            [dropped_warning(
                0,
                None,
                GRID,
                Reason::UnknownToken(name.to_owned())
            )],
            "{text}"
        );
    }
    for (raise, text) in [
        "{surface}",
        "{surface+1}",
        "{surface+2}",
        "{surface+3}",
        "{surface+4}",
    ]
    .into_iter()
    .enumerate()
    {
        let theme = Theme::from_layers(Mode::Light, vec![layer("raise", &[(GRID, text)])]);
        assert_eq!(dropped(&theme), [], "{text}");
        let step = u8::try_from(raise).unwrap();
        assert_eq!(
            theme.color(ColorToken::Grid),
            surface(&theme, step),
            "{text}"
        );
    }
}

#[test]
fn a_surface_that_reads_surface_is_dropped() {
    let base = Theme::new(Mode::Dark);
    let direct = layer("direct", &[(SURFACE_2, "{surface+1}")]);
    let theme = Theme::from_layers(Mode::Dark, vec![direct]);
    assert_eq!(
        dropped(&theme),
        [dropped_warning(0, None, SURFACE_2, Reason::SurfaceInLadder)],
        "directly"
    );
    assert_eq!(surface(&theme, 2), surface(&base, 2), "the base's step 2");

    // Through another token, in either order of the layers, the topmost value goes.
    let reads_grid = (SURFACE_1, "{color.grid}");
    let reads_surface = (GRID, "{surface}");
    let cases = [
        ([reads_grid, reads_surface], GRID),
        ([reads_surface, reads_grid], SURFACE_1),
    ];
    for ([lower, upper], gone) in cases {
        let layers = vec![layer("lower", &[lower]), layer("upper", &[upper])];
        let theme = Theme::from_layers(Mode::Dark, layers);
        assert_eq!(
            dropped(&theme),
            [dropped_warning(1, None, gone, Reason::SurfaceInLadder)],
            "{gone:?} on top"
        );
    }

    // In one layer, the token whose name comes last goes, whether the grid resolves before the
    // surface, through the crosshair, or while the surface resolves.
    let early = (CROSSHAIR, "{color.grid}");
    for values in [
        vec![reads_grid, reads_surface],
        vec![reads_grid, reads_surface, early],
    ] {
        let theme = Theme::from_layers(Mode::Dark, vec![layer("both", &values)]);
        assert_eq!(
            dropped(&theme),
            [dropped_warning(0, None, SURFACE_1, Reason::SurfaceInLadder)],
            "{values:?}"
        );
    }
    let mode = Some(Mode::Dark);
    let mut both = layer("both", &[reads_grid]);
    both.dark
        .insert(GRID, Value::parse_for(Kind::Color, "{surface}").unwrap());
    let theme = Theme::from_layers(Mode::Dark, vec![both]);
    assert_eq!(
        dropped(&theme),
        [dropped_warning(0, mode, GRID, Reason::SurfaceInLadder)],
        "a value for the mode counts above one for both"
    );
}

#[test]
fn a_surface_reading_a_resolved_relative_value_is_dropped() {
    // The text resolves first and reads the crosshair under the top layer, which reads
    // `{surface}`. The grid then reads surface-1 under the top layer, which reads that
    // crosshair, already resolved.
    let top = layer(
        "top",
        &[
            (TEXT, "below({color.crosshair})"),
            (GRID, "below({color.surface-1})"),
        ],
    );
    let surface = Value::parse_for(Kind::Color, "{color.crosshair}").unwrap();
    let relative = Value::parse_for(Kind::Color, "{surface}").unwrap();
    let mut both = Layer::new("both");
    both.set(SURFACE_1, surface.clone());
    both.set(CROSSHAIR, relative.clone());
    let mut dark = Layer::new("dark");
    dark.set(SURFACE_1, surface);
    dark.dark.insert(CROSSHAIR, relative);
    let cases = [(both, None, SURFACE_1), (dark, Some(Mode::Dark), CROSSHAIR)];
    for (under, mode, gone) in cases {
        let theme = Theme::from_layers(Mode::Dark, vec![under, top.clone()]);
        assert_eq!(
            dropped(&theme),
            [dropped_warning(0, mode, gone, Reason::SurfaceInLadder)],
            "{gone:?}"
        );
    }
}

#[test]
fn a_flat_ladder_is_a_warning() {
    for step in 1..=4 {
        let surface = Token::Color(ColorToken::surface(step));
        let under = ColorToken::surface(step - 1).name();
        let text = ["{", under, "}"].concat();
        let flat = layer("flat", &[(surface, &text)]);
        let theme = Theme::from_layers(Mode::Dark, vec![flat]);
        let flat: Vec<&Warning> = theme
            .warnings()
            .iter()
            .filter(|warning| matches!(warning, Warning::FlatLadder { .. }))
            .collect();
        assert_eq!(flat, [&Warning::FlatLadder { step }], "step {step}");
    }
    let lab = |lightness, a, b| Oklab {
        lightness,
        a,
        b,
        alpha: 1.0,
    };
    let origin = lab(0.5, 0.0, 0.0);
    assert!(
        (distance(origin, lab(0.53, 0.04, 0.0)) - 0.05).abs() < 1e-12,
        "lightness and a"
    );
    assert!(
        (distance(lab(0.5, 0.1, 0.0), lab(0.5, 0.1, -0.05)) - 0.05).abs() < 1e-12,
        "b"
    );
    assert!(
        (distance(lab(0.2, 0.0, 0.0), origin) - 0.3).abs() < 1e-12,
        "either way"
    );
    assert!(too_close(0.009_9), "just under");
    assert!(!too_close(0.01), "exactly the least step");
}

#[test]
fn old_names_still_read_with_a_warning() {
    let text = "color.surface = \"#203040\"\n\
                color.grid = \"mix(below({color.surface}), {color.surface}, 0.5)\"\n\
                color.crosshair = \"{color.surface}\"\n";
    let file = ThemeFile::parse("old", text).unwrap();
    assert_eq!(file.layer.renamed, ["color.surface"], "noted once");
    assert_eq!(
        file.layer.skipped,
        Vec::<alloc::string::String>::new(),
        "not skipped"
    );
    let theme = Theme::from_layers(Mode::Dark, vec![file.layer.clone()]);
    let set = Color::rgb(0x20, 0x30, 0x40);
    assert_eq!(theme.color(ColorToken::Surface1), set, "the key");
    assert_eq!(theme.color(ColorToken::Crosshair), set, "a reference");
    assert_eq!(
        theme.warnings().first(),
        Some(&Warning::Renamed {
            layer: 0,
            old: "color.surface".to_owned(),
            new: SURFACE_1,
        }),
        "{:?}",
        theme.warnings()
    );
    assert!(file.to_string().contains("color.surface-1 = "), "{file}");
    assert_eq!(Token::from_old_name("color.surface"), Some(SURFACE_1));
    assert_eq!(
        Token::from_old_name("color.surface-1"),
        None,
        "a new name isn't old"
    );

    let reference = ThemeFile::parse("old", "color.grid = \"alpha({color.surface}, 0.5)\"\n");
    assert_eq!(
        reference.unwrap().layer.renamed,
        ["color.surface"],
        "in a call"
    );
    let font = ThemeFile::parse("old", "font.ui = \"{font.mono}, ui\"\n");
    assert_eq!(
        font.unwrap().layer.renamed,
        Vec::<alloc::string::String>::new(),
        "a font"
    );
}

#[test]
fn values_list_the_names_they_refer_to() {
    let cases = [
        (
            Kind::Color,
            "mix({color.up}, below({color.down}), 0.5)",
            vec!["color.up", "color.down"],
        ),
        (
            Kind::Color,
            "alpha(#ffffff, 2 * {knob.contrast})",
            vec!["knob.contrast"],
        ),
        (
            Kind::Font,
            "Inter, {font.mono}, below({font.ui}), ui",
            vec!["font.mono", "font.ui"],
        ),
        (Kind::Dash, "4 2", vec![]),
        (Kind::Number, "2", vec![]),
    ];
    for (kind, text, names) in cases {
        assert_eq!(
            Value::parse_for(kind, text).unwrap().names(),
            names,
            "{text}"
        );
    }
}

#[test]
fn the_base_has_five_surface_relative_colours_and_three_more_in_dark_mode() {
    let relative = [
        ColorToken::Border,
        ColorToken::SelectedOptionEdge,
        ColorToken::Divider,
        ColorToken::SelectedOption,
        ColorToken::HeadingRule,
    ];
    // Washes of ink in light mode.
    let in_dark = [
        ColorToken::Track,
        ColorToken::SelectedRow,
        ColorToken::PaletteSelectedRow,
    ];
    for mode in Mode::ALL {
        let theme = Theme::new(mode);
        for token in ColorToken::ALL {
            let steps: Vec<Color> = (0..=Theme::TOP_STEP)
                .map(|step| theme.paint(Paint::Token(token), step))
                .collect();
            let moves = steps.windows(2).all(|pair| pair.first() != pair.last());
            let still = steps.windows(2).all(|pair| pair.first() == pair.last());
            if relative.contains(&token) || (mode == Mode::Dark && in_dark.contains(&token)) {
                assert!(moves, "{mode} {token:?}: {steps:?}");
            } else {
                assert!(still, "{mode} {token:?}: {steps:?}");
            }
        }
        assert_eq!(
            theme.paint(Paint::Token(ColorToken::SelectedOption), 2),
            surface(&theme, 2),
            "{mode}: a selected option is cut out of the track"
        );
    }
    let theme = Theme::new(Mode::Dark);
    assert_eq!(
        theme.paint(Paint::Token(ColorToken::SelectedRow), 2),
        surface(&theme, 3),
        "a selected row is a step up"
    );
    assert_eq!(
        theme.paint(Paint::Token(ColorToken::PaletteSelectedRow), 1),
        surface(&theme, 2),
        "the palette's selected row is a step up"
    );
}

#[test]
fn contrast_is_measured_on_each_step() {
    let flat = layer(
        "flat",
        &[(Token::Color(ColorToken::SelectedRowText), "{surface+1}")],
    );
    let theme = Theme::from_layers(Mode::Dark, vec![flat]);
    let ratios: Vec<(u8, f64)> = theme
        .warnings()
        .iter()
        .filter_map(|warning| {
            let Warning::LowContrast {
                front: ColorToken::SelectedRowText,
                back,
                step,
                ratio,
                ..
            } = warning
            else {
                return None;
            };
            assert_eq!(*back, ColorToken::SelectedRow);
            Some((*step, *ratio))
        })
        .collect();
    assert_eq!(
        ratios,
        [(0, 1.0), (1, 1.0), (2, 1.0), (3, 1.0)],
        "the text is the fill on every step"
    );
}

#[test]
fn old_length_names_still_read() {
    let cases = [
        ("size.text", LengthToken::TextMd),
        ("size.text-small", LengthToken::TextXs),
        ("size.text-large", LengthToken::TextXl),
    ];
    for (old, token) in cases {
        let file = ThemeFile::parse("old", &[old, " = 20\n"].concat()).unwrap();
        assert_eq!(file.layer.renamed, [old], "{old}");
        let theme = Theme::from_layers(Mode::Dark, vec![file.layer]);
        assert_eq!(theme.length(token), 20.0, "{old}");
        assert_eq!(Token::from_old_name(old), Some(Token::Length(token)));
    }
}
