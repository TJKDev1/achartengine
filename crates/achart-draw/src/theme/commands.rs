//! Draw commands with a theme's colours and lengths in place of their tokens.

use super::Theme;
use crate::{Command, Length, Paint, Stroke};

impl Theme {
    /// Puts the colours and lengths the theme gives in place of the tokens in `commands`, so a
    /// renderer drawing with another theme draws them as this one says. A host draws part of a
    /// window in a theme of its own this way, such as a chart with its own layer, while the rest
    /// keep their tokens for the window's theme. The commands inside a clip are resolved too.
    pub fn resolve_tokens(&self, commands: &mut [Command]) {
        for command in commands {
            match command {
                Command::FillRects { color, .. } | Command::FillTriangles { color, .. } => {
                    *color = Paint::Color(self.paint(*color));
                }
                Command::Segments { stroke, .. } | Command::Polyline { stroke, .. } => {
                    *stroke = Stroke {
                        color: Paint::Color(self.paint(stroke.color)),
                        width: Length::Pixels(self.pixels(stroke.width)),
                    };
                }
                Command::Text { size, color, .. } => {
                    *size = Length::Pixels(self.pixels(*size));
                    *color = Paint::Color(self.paint(*color));
                }
                Command::Clip { commands, .. } => self.resolve_tokens(commands),
            }
        }
    }
}
