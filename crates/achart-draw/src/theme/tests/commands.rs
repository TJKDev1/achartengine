//! Tests of resolving the tokens of draw commands.

use alloc::vec;
use alloc::vec::Vec;

use crate::theme::{ColorToken, LengthToken, Mode, Theme};
use crate::{Command, Length, Paint, Point, Rect, Stroke};

/// One command of each kind, in `color`, with `stroke`, and text of `size`, the clip holding a
/// fill in `color`.
fn every_command(color: Paint, stroke: Stroke, size: Length) -> Vec<Command> {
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
        Command::Text {
            origin,
            content: "a".into(),
            size,
            color,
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
    let theme = Theme::new(Mode::Dark);
    let up = Paint::Token(ColorToken::Up);
    let stroke = Stroke {
        color: up,
        width: Length::Token(LengthToken::LineWidth),
    };
    let mut commands = every_command(up, stroke, Length::Token(LengthToken::SmallTextSize));
    theme.resolve_tokens(&mut commands);
    let color = Paint::Color(theme.color(ColorToken::Up));
    let resolved = Stroke {
        color,
        width: Length::Pixels(theme.length(LengthToken::LineWidth)),
    };
    let size = Length::Pixels(theme.length(LengthToken::SmallTextSize));
    assert_eq!(commands, every_command(color, resolved, size));
}
