//! Moving draw commands up the ladder of surfaces (ADR 0061).

use crate::{Command, Paint};

/// Raises `commands` by `steps` of the ladder of surfaces, the commands inside clips too.
///
/// A host that draws a panel of its own into a draw list that lies lower, such as a dialog over a
/// window, raises the panel's commands to the panel's step, which [`Theme::raised_step`] gives. Tokens then resolve on that step instead
/// of the window's, and a [`Paint::Color`] stays as it is. [`Theme::paint`] stops tokens at step 4
/// and surfaces at step 3. Raising by 0 changes nothing.
///
/// [`Theme::paint`]: crate::theme::Theme::paint
/// [`Theme::raised_step`]: crate::theme::Theme::raised_step
///
/// ```
/// use achart_draw::theme::{Mode, Theme};
/// use achart_draw::{Command, Paint, raise};
///
/// let theme = Theme::new(Mode::Dark);
/// let mut dialog = [Command::FillRects { color: Paint::Surface(0), rects: Vec::new() }];
/// raise(&mut dialog, theme.raised_step(3));
/// assert_eq!(dialog, [Command::FillRects { color: Paint::Surface(3), rects: Vec::new() }]);
/// ```
pub fn raise(commands: &mut [Command], steps: u8) {
    if steps == 0 {
        return;
    }
    for command in commands {
        match command {
            Command::FillRects { color, .. }
            | Command::FillTriangles { color, .. }
            | Command::Text { color, .. }
            | Command::Shadow { color, .. } => *color = raised(*color, steps),
            Command::Segments { stroke, .. }
            | Command::Polyline { stroke, .. }
            | Command::StrokeRects { stroke, .. } => stroke.color = raised(stroke.color, steps),
            Command::Clip { commands, .. } => raise(commands, steps),
        }
    }
}

const fn raised(paint: Paint, steps: u8) -> Paint {
    match paint {
        Paint::Color(_) => paint,
        Paint::Token(token) => Paint::Raised(token, steps),
        Paint::Raised(token, by) => Paint::Raised(token, by.saturating_add(steps)),
        Paint::Surface(by) => Paint::Surface(by.saturating_add(steps)),
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::raise;
    use crate::theme::{ColorToken, FontToken, LengthToken, WeightToken};
    use crate::{Color, Command, Dash, Paint, Point, Rect, Stroke};

    /// One command of each kind, all in `color`, the last inside a clip.
    fn each_kind(color: Paint) -> Vec<Command> {
        let stroke = Stroke {
            color,
            width: LengthToken::ThinLineWidth.into(),
            dash: Dash::SOLID,
        };
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        let size = LengthToken::TextMd.into();
        vec![
            Command::FillRects {
                color,
                rects: Vec::new(),
            },
            Command::FillTriangles {
                color,
                triangles: Vec::new(),
            },
            Command::Text {
                origin: Point::new(0.0, 0.0),
                content: "a".into(),
                size,
                color,
                font: FontToken::Ui.into(),
                weight: WeightToken::Text.into(),
            },
            Command::Shadow {
                rect,
                radius: size,
                color,
                offset: size,
                blur: size,
            },
            Command::Segments {
                stroke,
                segments: Vec::new(),
            },
            Command::Polyline {
                stroke,
                points: Vec::new(),
            },
            Command::StrokeRects {
                stroke,
                rects: Vec::new(),
            },
            Command::Clip {
                offset: Point::new(0.0, 0.0),
                rect,
                commands: vec![Command::FillRects {
                    color,
                    rects: Vec::new(),
                }],
            },
        ]
    }

    #[test]
    fn every_command_moves_up_and_a_plain_colour_stays() {
        let border = ColorToken::Border;
        let red = Paint::Color(Color::rgb(255, 0, 0));
        for (from, to) in [
            (Paint::Token(border), Paint::Raised(border, 2)),
            (Paint::Raised(border, 1), Paint::Raised(border, 3)),
            (
                Paint::Raised(border, u8::MAX),
                Paint::Raised(border, u8::MAX),
            ),
            (Paint::Surface(1), Paint::Surface(3)),
            (Paint::Surface(u8::MAX), Paint::Surface(u8::MAX)),
            (red, red),
        ] {
            let mut commands = each_kind(from);
            raise(&mut commands, 2);
            assert_eq!(commands, each_kind(to), "{from:?}");
            let mut still = each_kind(from);
            raise(&mut still, 0);
            assert_eq!(still, each_kind(from), "{from:?} by 0");
        }
    }
}
