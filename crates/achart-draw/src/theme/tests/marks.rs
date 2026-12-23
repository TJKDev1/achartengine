//! The host-only marks of live and paper trading, and who made a theme (ADR 0061).

use alloc::borrow::ToOwned;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

use super::super::contrast::{hue_apart, is_colourful, marks_apart, too_close_to_mark};
use super::super::{
    About, ColorToken, Layer, Mode, Problem, Reason, Theme, ThemeFile, Token, Warning,
};
use super::{dropped, dropped_warning, layer};
use crate::Color;

const LIVE: Token = Token::Color(ColorToken::Live);
const PAPER: Token = Token::Color(ColorToken::Paper);
const ACCENT: Token = Token::Color(ColorToken::Accent);

fn trusted(name: &str, values: &[(Token, &str)]) -> Layer {
    Layer {
        trusted: true,
        ..layer(name, values)
    }
}

fn marks_too_close(theme: &Theme) -> Vec<Warning> {
    theme
        .warnings()
        .iter()
        .filter(|warning| matches!(warning, Warning::MarksTooClose { .. }))
        .cloned()
        .collect()
}

#[test]
fn only_trusted_layers_set_the_marks() {
    let base = Theme::new(Mode::Dark);
    let teal = "oklch(0.8 0.12 160)";
    let sent = layer("sent", &[(LIVE, teal), (PAPER, "#ffffff")]);
    let theme = Theme::from_layers(Mode::Dark, vec![sent]);
    assert_eq!(
        dropped(&theme),
        [
            dropped_warning(0, None, LIVE, Reason::Untrusted),
            dropped_warning(0, None, PAPER, Reason::Untrusted),
        ],
        "a layer from a file is dropped"
    );
    assert_eq!(theme.color(ColorToken::Live), base.color(ColorToken::Live));

    let own = trusted("own", &[(LIVE, "oklch(0.77 0.16 230)")]);
    let theme = Theme::from_layers(Mode::Dark, vec![own]);
    assert_eq!(theme.warnings(), [], "a trusted layer sets it");
    assert_ne!(theme.color(ColorToken::Live), base.color(ColorToken::Live));
}

#[test]
fn only_the_marks_refer_to_the_marks() {
    let leak = layer(
        "leak",
        &[
            (ACCENT, "{color.live}"),
            (
                Token::Color(ColorToken::Up),
                "mix({color.paper}, #ffffff, 0.5)",
            ),
        ],
    );
    let theme = Theme::from_layers(Mode::Dark, vec![leak]);
    assert_eq!(
        dropped(&theme),
        [
            dropped_warning(0, None, ACCENT, Reason::HostOnly("color.live".to_owned())),
            dropped_warning(
                0,
                None,
                Token::Color(ColorToken::Up),
                Reason::HostOnly("color.paper".to_owned())
            ),
        ]
    );
    assert_eq!(
        Reason::HostOnly("color.live".to_owned()).to_string(),
        "only the host may use `color.live`"
    );
    assert_eq!(
        Reason::Untrusted.to_string(),
        "only a trusted layer may set it"
    );
    let pair = trusted("pair", &[(PAPER, "mix({color.live}, #808080, 0.9)")]);
    let theme = Theme::from_layers(Mode::Dark, vec![pair]);
    assert_eq!(dropped(&theme), [], "paper may follow live");
}

#[test]
fn marks_too_close_fall_back_to_the_layer_below() {
    let base = Theme::new(Mode::Dark);
    let apart = "oklch(0.77 0.16 230)";
    let lower = trusted("lower", &[(LIVE, apart)]);
    // `#5b8cff` is the dark accent, so paper set above lies on it.
    let upper = trusted("upper", &[(PAPER, "#5b8cff")]);
    let theme = Theme::from_layers(Mode::Dark, vec![lower.clone(), upper]);
    assert_eq!(
        marks_too_close(&theme),
        [Warning::MarksTooClose { layer: Some(1) }]
    );
    let lower_alone = Theme::from_layers(Mode::Dark, vec![lower]);
    assert_eq!(
        theme.color(ColorToken::Live),
        lower_alone.color(ColorToken::Live),
        "live from the layer below"
    );
    assert_eq!(
        theme.color(ColorToken::Paper),
        base.color(ColorToken::Paper),
        "paper from the base"
    );

    let mut dark = trusted("dark", &[]);
    dark.dark
        .insert(LIVE, super::super::Value::parse("#5b8cff").unwrap());
    let theme = Theme::from_layers(Mode::Dark, vec![dark]);
    assert_eq!(
        marks_too_close(&theme),
        [Warning::MarksTooClose { layer: Some(0) }],
        "a value for the mode"
    );
    assert_eq!(theme.color(ColorToken::Live), base.color(ColorToken::Live));

    // A theme whose accent lies on the base's live mark keeps the mark, with a warning.
    let live = base.color(ColorToken::Live);
    let hex = alloc::format!("#{:02x}{:02x}{:02x}", live.r, live.g, live.b);
    let theme = Theme::from_layers(Mode::Dark, vec![layer("blue", &[(ACCENT, &hex)])]);
    assert_eq!(
        marks_too_close(&theme),
        [Warning::MarksTooClose { layer: None }]
    );
    assert_eq!(theme.color(ColorToken::Live), live);
}

#[test]
fn the_marks_stand_apart_by_distance_and_hue() {
    let grey = Color::rgb(0x80, 0x80, 0x80);
    let live = Color::rgb(0x00, 0x66, 0xff);
    let paper = Color::rgb(0xff, 0xff, 0xff);
    let colors = |close: Option<(ColorToken, u8, Color)>| {
        move |token: ColorToken, step: u8| match (token, close) {
            (ColorToken::Live, _) => live,
            (ColorToken::Paper, _) => paper,
            (_, Some((near, on, color))) if near == token && on == step => color,
            _ => grey,
        }
    };
    assert!(marks_apart(colors(None)), "apart");
    let cases = [
        (Color::rgb(0x00, 0x60, 0xf0), 0, "near live"),
        (Color::rgb(0xf8, 0xf8, 0xf8), 0, "near paper"),
        (Color::rgb(0x00, 0x66, 0xff), 3, "on step 3"),
        // Far in lightness from live, but of its hue.
        (Color::rgb(0x00, 0x22, 0x55), 1, "of the same hue"),
    ];
    for (color, step, case) in cases {
        let close = Some((ColorToken::Line, step, color));
        assert!(!marks_apart(colors(close)), "{case}");
    }
    for outline in [ColorToken::Border, ColorToken::SelectedOptionEdge] {
        assert!(
            marks_apart(colors(Some((outline, 0, paper)))),
            "paper may lie close to {outline:?}"
        );
        assert!(
            !marks_apart(colors(Some((outline, 0, live)))),
            "and live may not"
        );
    }
    let unseen = Color { a: 0, ..live };
    assert!(
        marks_apart(colors(Some((ColorToken::ListRule, 0, unseen)))),
        "an invisible colour"
    );
    let dull = Color::rgb(0x40, 0x44, 0x4c);
    assert!(
        marks_apart(colors(Some((ColorToken::Line, 0, dull)))),
        "a grey of live's hue isn't colourful"
    );
    // A red line lies within 30 degrees of hue 0, which a grey's hue reads as.
    let grey_live = |token: ColorToken, step: u8| match (token, step) {
        (ColorToken::Live, _) => Color::rgb(0x30, 0x30, 0x30),
        (ColorToken::Line, _) => Color::rgb(0xd0, 0x30, 0x30),
        _ => colors(None)(token, step),
    };
    assert!(
        marks_apart(grey_live),
        "a grey live mark has no hue to compare"
    );
    assert!(is_colourful(0.040_1) && !is_colourful(0.04));
    assert!(too_close_to_mark(0.099_9));
    assert!(!too_close_to_mark(0.1));
    assert!(hue_apart(0.0, 30.0) && hue_apart(350.0, 20.0));
    assert!(!hue_apart(0.0, 29.9) && !hue_apart(350.0, 19.9));
}

#[test]
fn about_says_who_made_a_theme() {
    let text = "about.name = \"Stone\"\n\
                about.author = \"A. Person\"\n\
                about.version = \"1.2\"\n\
                about.description = \"Warm greys\"\n\
                about.license = \"CC0-1.0\"\n\
                about.homepage = \"https://example.com\"\n\
                knob.roundness = 1.25\n";
    let file = ThemeFile::parse("stone", text).unwrap();
    let about = About {
        name: Some("Stone".to_owned()),
        author: Some("A. Person".to_owned()),
        version: Some("1.2".to_owned()),
        description: Some("Warm greys".to_owned()),
        license: Some("CC0-1.0".to_owned()),
    };
    assert_eq!(file.layer.about, about);
    assert_eq!(
        file.layer.skipped,
        ["about.homepage"],
        "an unknown about name"
    );
    let written = file.to_string();
    assert!(
        written.starts_with("about.name = \"Stone\"\nabout.author = \"A. Person\"\n"),
        "{written}"
    );
    assert_eq!(
        ThemeFile::parse("stone", &written).unwrap().layer.about,
        about,
        "written back"
    );
    let theme = Theme::from_layers(Mode::Dark, vec![file.layer.clone(), Layer::new("changes")]);
    assert_eq!(
        theme.about(),
        Some(&about),
        "the topmost layer that gives one"
    );
    assert_eq!(Theme::new(Mode::Dark).about(), None);
    assert!(About::default().is_empty());
    assert!(!about.is_empty());

    let errors = [
        (
            "[dark]\nabout.name = \"Stone\"\n",
            Problem::InSection("about.name".to_owned()),
        ),
        (
            "about.name = Stone\n",
            Problem::NeedsQuotes("Stone".to_owned()),
        ),
        (
            "about.name = \"a\"\nabout.name = \"b\"\n",
            Problem::Repeated("about.name".to_owned()),
        ),
    ];
    for (text, problem) in errors {
        let error = ThemeFile::parse("bad", text).unwrap_err();
        assert_eq!(error.problem, problem, "{text}");
    }
}
