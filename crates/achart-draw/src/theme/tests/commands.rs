//! Tests of resolving the tokens of draw commands.

use alloc::vec;
use alloc::vec::Vec;

use crate::theme::{
    ColorToken, DashToken, FontToken, Kind, Layer, LengthToken, Mode, Theme, Token, Value,
    WeightToken,
};
use crate::{Command, Dash, Font, Length, Paint, Point, Rect, Stroke, Weight};

/// One command of each kind, in `color`, with `stroke`, text of `size` and `weight`, and a shadow
/// whose lengths are all `size`, the clip holding a fill in `color`.
#[expect(clippy::too_many_lines, reason = "one command of each kind")]
fn every_command(
    color: Paint,
    stroke: Stroke,
    size: Length,
    weight: Weight,
    font: Font,
) -> Vec<Command> {
    let origin = Point::new(0.0, 0.0);
    vec![
        Command::FillRects {
            color,
            rects: vec![Rect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            }],
        },
        Command::FillTriangles {
            color,
            triangles: vec![[origin; 3]],
        },
        Command::Segments {
            stroke,
            segments: vec![[origin; 2]],
        },
        Command::Polyline {
            stroke,
            points: vec![origin],
        },
        Command::StrokeRects {
            stroke,
            rects: vec![Rect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            }],
        },
        Command::Text {
            origin,
            content: "a".into(),
            size,
            color,
            font,
            weight,
        },
        Command::Shadow {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            radius: size,
            color,
            offset: size,
            blur: size,
        },
        Command::Clip {
            offset: origin,
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            commands: vec![Command::FillRects {
                color,
                rects: Vec::new(),
            }],
        },
    ]
}

#[test]
fn resolving_tokens_puts_the_themes_values_in_every_command() {
    // The `color-blind` layer dashes series 5, which the base draws solid.
    let theme = Theme::from_layers(Mode::Dark, vec![Layer::color_blind()]);
    let up = Paint::Token(ColorToken::Up);
    let stroke = Stroke {
        color: up,
        width: Length::Token(LengthToken::LineWidth),
        dash: Dash::Token(DashToken::Series5),
    };
    let strong = Weight::Token(WeightToken::Strong);
    let mut commands = every_command(
        up,
        stroke,
        Length::Token(LengthToken::TextXs),
        strong,
        FontToken::Mono.into(),
    );
    theme.resolve_tokens(&mut commands, 0);
    let color = Paint::Color(theme.color(ColorToken::Up));
    let dash = theme.dash(Dash::Token(DashToken::Series5));
    assert!(!dash.is_solid(), "a dash to resolve");
    let resolved = Stroke {
        color,
        width: Length::Pixels(theme.length(LengthToken::LineWidth)),
        dash: Dash::Pattern(dash),
    };
    let size = Length::Pixels(theme.length(LengthToken::TextXs));
    let weight = Weight::Number(theme.weight(strong));
    assert_eq!(
        commands,
        every_command(color, resolved, size, weight, theme.font(FontToken::Mono))
    );
}

#[test]
fn resolving_tokens_draws_on_the_step_given() {
    let mut raised = Layer::new("raised");
    let grid = Value::parse_for(Kind::Color, "{surface+1}").unwrap();
    raised.set(Token::Color(ColorToken::Grid), grid);
    let theme = Theme::from_layers(Mode::Dark, vec![raised]);
    let grid = Paint::Token(ColorToken::Grid);
    let stroke = Stroke {
        color: grid,
        width: Length::Pixels(1.0),
        dash: Dash::SOLID,
    };
    let weight = Weight::Number(400);
    let size = Length::Pixels(11.0);
    let mut commands = every_command(grid, stroke, size, weight, FontToken::Mono.into());
    theme.resolve_tokens(&mut commands, 2);
    let color = Paint::Color(theme.color(ColorToken::Surface3));
    let stroke = Stroke { color, ..stroke };
    assert_eq!(
        commands,
        every_command(color, stroke, size, weight, theme.font(FontToken::Mono))
    );
}
