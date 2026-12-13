//! Text in the theme's fonts and weights.

use alloc::string::String;

use achart_draw::theme::{FontToken, Kind, Layer, Theme, Value, WeightToken};
use achart_draw::{Command, Font, Length, Point, Weight};

use super::{RED, calls_in};
use crate::Call::{FillText, SetFont};

fn text(font: Font, weight: Weight) -> Command {
    Command::Text {
        origin: Point::new(3.5, 20.25),
        content: String::from("1.25"),
        size: Length::Pixels(12.0),
        color: RED,
        font,
        weight,
    }
}

/// The font string `command` sets in `theme`.
fn font_in(theme: &Theme, command: Command) -> String {
    let calls = calls_in(theme, &[command], 1.0);
    assert!(
        matches!(calls.last(), Some(FillText(..))),
        "the text is drawn"
    );
    let font = calls.into_iter().find_map(|call| {
        if let SetFont(font) = call {
            Some(font)
        } else {
            None
        }
    });
    font.unwrap_or_default()
}

#[test]
fn each_generic_family_becomes_css() {
    let mut layer = Layer::new("fonts");
    layer.set(
        FontToken::Axis,
        Value::parse_for(Kind::Font, "Charter, serif").unwrap(),
    );
    let theme = Theme::default().with(layer);
    let regular = Weight::Token(WeightToken::Text);
    let cases = [
        (
            FontToken::Ui,
            "400 12px \"Inter\", system-ui, sans-serif",
            "ui",
        ),
        (FontToken::Mono, "400 12px ui-monospace, monospace", "mono"),
        (FontToken::Axis, "400 12px \"Charter\", serif", "serif"),
    ];
    for (font, css, case) in cases {
        assert_eq!(font_in(&theme, text(font.into(), regular)), css, "{case}");
    }
}

#[test]
fn text_draws_at_the_weight_it_names() {
    let ui = Font::Token(FontToken::Ui);
    let cases = [
        (Weight::Token(WeightToken::Strong), "600", "a token"),
        (Weight::Number(740), "700", "a number, rounded"),
    ];
    for (weight, css, case) in cases {
        let font = font_in(&Theme::default(), text(ui, weight));
        assert_eq!(
            font,
            alloc::format!("{css} 12px \"Inter\", system-ui, sans-serif"),
            "{case}"
        );
    }
}
