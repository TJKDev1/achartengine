//! Draw commands with a theme's values in place of their tokens.

use super::Theme;
use crate::{Command, Dash, Length, Paint, Stroke, Weight};

impl Theme {
    /// Puts the colours, lengths, dashes and weights the theme gives in place of the tokens in
    /// `commands`, drawn on step `step` of the ladder of surfaces ([`Theme::paint`]), so a
    /// renderer drawing with another theme draws them as this one says. A host draws part of a
    /// window in a theme of its own this way, such as a chart with its own layer, while the rest
    /// keep their tokens for the window's theme. The commands inside a clip are resolved too.
    ///
    /// A [`Font`](crate::Font) is always a token, so text keeps its font token and takes the
    /// families from the theme the renderer draws with (#383).
    pub fn resolve_tokens(&self, commands: &mut [Command], step: u8) {
        for command in commands {
            match command {
                Command::FillRects { color, .. } | Command::FillTriangles { color, .. } => {
                    *color = Paint::Color(self.paint(*color, step));
                }
                Command::Segments { stroke, .. }
                | Command::Polyline { stroke, .. }
                | Command::StrokeRects { stroke, .. } => {
                    *stroke = Stroke {
                        color: Paint::Color(self.paint(stroke.color, step)),
                        width: Length::Pixels(self.pixels(stroke.width)),
                        dash: Dash::Pattern(self.dash(stroke.dash)),
                    };
                }
                Command::Text {
                    size,
                    color,
                    weight,
                    ..
                } => {
                    *size = Length::Pixels(self.pixels(*size));
                    *color = Paint::Color(self.paint(*color, step));
                    *weight = Weight::Number(self.weight(*weight));
                }
                Command::Shadow {
                    radius,
                    color,
                    offset,
                    blur,
                    ..
                } => {
                    *color = Paint::Color(self.paint(*color, step));
                    for length in [radius, offset, blur] {
                        *length = Length::Pixels(self.pixels(*length));
                    }
                }
                Command::Clip { commands, .. } => self.resolve_tokens(commands, step),
            }
        }
    }
}
