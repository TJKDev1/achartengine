//! Fonts, weights and dashes in the theme (ADR 0061).

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use super::super::{
    BuiltIn, DashToken, FontToken, Knob, LengthToken, Mode, MotionToken, Reason, Resolved, Theme,
    ThemeFile, Token, Value, WeightToken,
};
use super::{UP, dropped, dropped_warning, layer};
use crate::{Dash, DashPattern, Font, Weight};

const UI: Token = Token::Font(FontToken::Ui);
const MONO: Token = Token::Font(FontToken::Mono);
const AXIS: Token = Token::Font(FontToken::Axis);
const TEXT: Token = Token::Weight(WeightToken::Text);
const STRONG: Token = Token::Weight(WeightToken::Strong);
const GRID: Token = Token::Dash(DashToken::Grid);

fn families(theme: &Theme, token: FontToken) -> Vec<String> {
    theme.families(&Font::Token(token)).to_vec()
}

fn weight(theme: &Theme, token: WeightToken) -> u16 {
    theme.weight(Weight::Token(token))
}

fn dash(theme: &Theme, token: DashToken) -> DashPattern {
    theme.dash(Dash::Token(token))
}

fn pattern(lengths: &[f32]) -> DashPattern {
    DashPattern::new(lengths).unwrap()
}

fn with(values: &[(Token, &str)]) -> Theme {
    Theme::new(Mode::Light).with(layer("user", values))
}

#[test]
fn the_base_draws_inter_at_400_with_solid_lines_but_for_the_crosshair() {
    for mode in Mode::ALL {
        let base = Theme::new(mode);
        assert_eq!(families(&base, FontToken::Ui), ["Inter", "ui"], "{mode}");
        assert_eq!(families(&base, FontToken::Mono), ["mono"], "{mode}");
        assert_eq!(families(&base, FontToken::Axis), ["Inter", "ui"], "{mode}");
        let weights = WeightToken::ALL.map(|token| weight(&base, token));
        assert_eq!(weights, [400, 500, 600, 600], "{mode}");
        for token in DashToken::ALL {
            let expected = if token == DashToken::Crosshair {
                DashPattern::new(&[4.0, 4.0]).unwrap()
            } else {
                DashPattern::SOLID
            };
            assert_eq!(dash(&base, token), expected, "{mode} {token:?}");
        }
    }
}

#[test]
fn resolved_fonts_share_the_themes_family_lists() {
    let theme = Theme::default();
    for token in FontToken::ALL {
        let font = theme.font(token);
        assert_eq!(font.token(), token);
        assert!(core::ptr::eq(
            theme.families(&Font::Token(token)),
            theme.families(&font)
        ));
    }
}

#[test]
fn fonts_splice_in_other_fonts() {
    let theme = with(&[
        (UI, "Charter, {font.mono}"),
        (MONO, "Iosevka"),
        (AXIS, "ui, Inter, inter, {font.ui}"),
    ]);
    assert_eq!(dropped(&theme), [], "everything resolves");
    assert_eq!(
        families(&theme, FontToken::Mono),
        ["Iosevka", "ui"],
        "a list without a generic family at the end gets ui"
    );
    assert_eq!(
        families(&theme, FontToken::Ui),
        ["Charter", "Iosevka", "ui"],
        "the mono font spliced in"
    );
    assert_eq!(
        families(&theme, FontToken::Axis),
        ["Inter", "Charter", "Iosevka", "ui"],
        "a family listed twice keeps its first place, and ui moves to the end"
    );

    let below = Theme::new(Mode::Dark)
        .with(layer("theme", &[(UI, "Charter, below({font.ui})")]))
        .with(layer("user", &[(UI, "serif, below({font.ui})")]));
    assert_eq!(
        families(&below, FontToken::Ui),
        ["serif", "Charter", "Inter", "ui"],
        "each layer adds to the font under it"
    );
}

#[test]
fn weights_round_to_hundreds() {
    let theme = with(&[
        (TEXT, "449"),
        (STRONG, "{weight.text} * 1.5"),
        (Token::Weight(WeightToken::Selected), "1.26 * {weight.text}"),
    ]);
    assert_eq!(dropped(&theme), [], "everything resolves");
    assert_eq!(weight(&theme, WeightToken::Text), 400, "a literal rounds");
    assert_eq!(
        weight(&theme, WeightToken::Strong),
        600,
        "a weight times a number, from the rounded weight"
    );
    assert_eq!(
        weight(&theme, WeightToken::Selected),
        500,
        "a number times a weight"
    );
    for (text, expected) in [("1e300", 900), ("-5", 100), ("450", 500)] {
        let theme = with(&[(TEXT, text)]);
        assert_eq!(weight(&theme, WeightToken::Text), expected, "{text}");
        assert_eq!(theme.resolved(TEXT), Resolved::Weight(expected), "{text}");
    }
    let base = Theme::default();
    assert_eq!(base.weight(Weight::Number(450)), 500, "a number rounds too");
    assert_eq!(base.weight(Weight::Number(0)), 100, "and is clamped");
}

#[test]
fn dashes_repeat_odd_lists() {
    let cases: [(&str, &[f32]); 6] = [
        ("none", &[]),
        ("4 3", &[4.0, 3.0]),
        ("2", &[2.0, 2.0]),
        ("6 2 0 2", &[6.0, 2.0, 0.0, 2.0]),
        ("1 2 3", &[1.0, 2.0, 3.0, 1.0, 2.0, 3.0]),
        ("1 1 1 1 1 1 1 1", &[1.0; 8]),
    ];
    for (text, lengths) in cases {
        let theme = with(&[(GRID, text)]);
        assert_eq!(dropped(&theme), [], "{text}");
        assert_eq!(dash(&theme, DashToken::Grid).lengths(), lengths, "{text}");
    }

    let referred = with(&[
        (GRID, "4 3"),
        (Token::Dash(DashToken::Series2), "{dash.grid}"),
    ]);
    assert_eq!(
        dash(&referred, DashToken::Series2),
        pattern(&[4.0, 3.0]),
        "a dash may name another"
    );
    let own = pattern(&[1.0, 2.0]);
    assert_eq!(
        Theme::default().dash(Dash::Pattern(own)),
        own,
        "a pattern stays"
    );
}

#[test]
fn dashes_that_make_no_pattern_are_the_wrong_kind() {
    for text in ["1 2 3 4 5", "1 1 1 1 1 1 1 1 1 1", "-1 2", "0 0", "1e40 1"] {
        let theme = with(&[(GRID, text)]);
        assert_eq!(
            dropped(&theme),
            [dropped_warning(0, None, GRID, Reason::WrongKind)],
            "{text}"
        );
        assert_eq!(dash(&theme, DashToken::Grid), DashPattern::SOLID, "{text}");
    }
}

#[test]
fn fonts_weights_and_dashes_keep_to_their_kinds() {
    let wrong = [
        (UI, "{color.up}"),
        (UI, "{weight.text}"),
        (UI, "Charter, {dash.grid}"),
        (TEXT, "{color.up}"),
        (TEXT, "{width.line}"),
        (TEXT, "{font.mono}"),
        (TEXT, "{dash.grid}"),
        (GRID, "{weight.text}"),
        (GRID, "{dash.crosshair} * 2"),
        (UP, "{font.ui}"),
        (UP, "{weight.text}"),
        (UP, "{dash.grid}"),
        (Token::Length(LengthToken::LineWidth), "{weight.text}"),
        (Token::Length(LengthToken::LineWidth), "{font.ui}"),
        (Token::Length(LengthToken::LineWidth), "{dash.grid}"),
        (Token::Motion(MotionToken::Fast), "{weight.text}"),
        (Token::Motion(MotionToken::Fast), "{font.ui}"),
        (Token::Motion(MotionToken::Fast), "{dash.grid}"),
        (Token::Knob(Knob::Contrast), "{weight.text}"),
        (Token::Knob(Knob::Contrast), "{font.ui}"),
        (Token::Knob(Knob::Contrast), "{dash.grid}"),
        (Token::Knob(Knob::Contrast), "{font.ui} * 2"),
        (Token::Knob(Knob::Contrast), "{weight.text} * {width.line}"),
    ];
    for (token, text) in wrong {
        let theme = with(&[(token, text)]);
        assert_eq!(
            dropped(&theme),
            [dropped_warning(0, None, token, Reason::WrongKind)],
            "{} = {text}",
            token.name()
        );
    }

    let mut numbers = layer("user", &[]);
    numbers.set(UI, Value::parse("2").unwrap());
    numbers.set(GRID, Value::parse("2").unwrap());
    let theme = Theme::new(Mode::Light).with(numbers);
    assert_eq!(
        dropped(&theme),
        [
            dropped_warning(0, None, UI, Reason::WrongKind),
            dropped_warning(0, None, GRID, Reason::WrongKind),
        ],
        "a number is neither a font nor a dash"
    );
}

#[test]
fn the_source_of_a_font_weight_or_dash_is_as_written() {
    let base = Theme::default();
    assert_eq!(base.source(UI).value.to_string(), "Inter, ui", "font.ui");
    assert_eq!(base.source(GRID).value.to_string(), "none", "dash.grid");
    assert_eq!(
        base.source(STRONG).value.to_string(),
        "600",
        "weight.strong"
    );
}

#[test]
fn theme_files_read_values_by_their_tokens_kind() {
    let text = "
font.ui = \"Charter, {font.mono}\"
weight.strong = 700
dash.grid = \"4 3\"
dash.crosshair = 2
";
    let file = ThemeFile::parse("print", text).unwrap();
    let theme = file.theme(Mode::Light).unwrap();
    assert_eq!(families(&theme, FontToken::Ui), ["Charter", "mono"]);
    assert_eq!(weight(&theme, WeightToken::Strong), 700);
    assert_eq!(dash(&theme, DashToken::Grid), pattern(&[4.0, 3.0]));
    assert_eq!(dash(&theme, DashToken::Crosshair), pattern(&[2.0]));
    let written = file.to_string();
    assert_eq!(
        ThemeFile::parse("print", &written).unwrap(),
        file,
        "{written}"
    );
}

#[test]
fn the_color_blind_layer_dashes_the_last_four_series() {
    for mode in Mode::ALL {
        let theme = BuiltIn::ColorBlind.theme(mode);
        let patterns = DashToken::ALL.map(|token| dash(&theme, token));
        let (solid, dashed) = patterns.split_at(7);
        let base = DashToken::ALL.map(|token| dash(&Theme::new(mode), token));
        assert_eq!(solid, &base[..7], "{mode}: as without the layer");
        assert_eq!(
            dashed,
            [
                pattern(&[4.0, 2.0]),
                pattern(&[0.0, 2.0]),
                pattern(&[6.0, 2.0, 0.0, 2.0]),
                pattern(&[8.0, 3.0, 2.0, 3.0]),
            ],
            "{mode}"
        );
        assert_eq!(theme.warnings(), [], "{mode}");
    }
}
