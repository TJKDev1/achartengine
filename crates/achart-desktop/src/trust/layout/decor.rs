//! Bands behind groups of rows, the pinned heading and the toast above the footer.

use achart_draw::text::Run;
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Length, Paint, Point, Rect};
use achart_ui::{Gap, TextStyle, Widget};
use achart_view::ControlId;

use super::{Laid, Panel, Tree, button_row, row};

/// A group of rows drawn on a fill across the panel, with a bar at its left edge.
#[derive(Clone, Copy, Debug)]
pub(super) struct Band {
    /// The first row of the group, by index.
    pub(super) first: usize,
    /// The last row of the group, by index.
    pub(super) last: usize,
    /// What fills the band, or `None` for the bar alone.
    pub(super) fill: Option<ColorToken>,
    /// The bar's colour.
    pub(super) accent: ColorToken,
}

/// A toast laid out at the column's left edge, which the panel pins above its footer, and what
/// fills it.
#[derive(Debug)]
pub(super) struct Toast {
    pub(super) laid: Laid,
    pub(super) fill: ColorToken,
}

impl Panel<'_> {
    /// How many rows the column has, for [`band`](Self::band).
    pub(crate) fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// Marks the rows added since the column had `start` of them as a band, which
    /// [`finish`](Self::finish) draws behind them: `fill`, if any, across the panel, with a bar
    /// in `accent` at its left edge.
    pub(crate) fn band(&mut self, start: usize, fill: Option<ColorToken>, accent: ColorToken) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        if start <= last {
            self.bands.push(Band {
                first: start,
                last,
                fill,
                accent,
            });
        }
    }

    /// Pins `tree`, whose controls are `ids`, above the footer as a toast, outside the column
    /// that scrolls: its words in `ink` on `fill` as wide as they
    /// are.
    pub(crate) fn toast(
        &mut self,
        tree: &Tree,
        ids: &[ControlId],
        (fill, ink): (ColorToken, ColorToken),
    ) {
        let mut laid = self.lay(tree, self.width, ids);
        for command in &mut laid.commands {
            if let Command::Text { color, .. } = command {
                *color = Paint::Token(ink);
            }
        }
        self.toast = Some(Toast { laid, fill });
    }

    /// The toast's fill, as wide as its content and a margin around it, for a toast placed
    /// with its top left corner at `at`.
    pub(super) fn toast_fill(&self, toast: &Toast, at: Point) -> Command {
        let margin = self.padding / 2.0;
        let pad = self.theme.length(LengthToken::SmallSpace) / 2.0;
        let width = self.content_right(&toast.laid) + 2.0 * margin;
        fill_rect(
            toast.fill,
            at.x - margin,
            at.y - pad,
            width,
            toast.laid.height + 2.0 * pad,
        )
    }

    /// Moves the row's first button left so its label starts at the column's left edge, as plain
    /// text would, for a quiet button that draws its label alone.
    pub(crate) fn align_first_label(&mut self) {
        let Some(row) = self.rows.last_mut() else {
            return;
        };
        let Some((_, button)) = row
            .laid
            .controls
            .iter_mut()
            .min_by(|(_, a), (_, b)| a.x.total_cmp(&b.x))
        else {
            return;
        };
        let start = *button;
        let label = row
            .laid
            .commands
            .iter_mut()
            .find_map(|command| match command {
                Command::Text { origin, .. } if contains(start, *origin) => Some(origin),
                Command::Text { .. }
                | Command::FillRects { .. }
                | Command::FillTriangles { .. }
                | Command::Segments { .. }
                | Command::Polyline { .. }
                | Command::StrokeRects { .. }
                | Command::Shadow { .. }
                | Command::Clip { .. } => None,
            });
        let Some(label) = label else {
            return;
        };
        button.x -= label.x - start.x;
        label.x = start.x;
    }

    /// The pinned heading: `title` in bold, then `buttons` at the right, with the trust mark
    /// before the title when one is set.
    pub(crate) fn heading_with_buttons(&mut self, title: &str, buttons: &[super::ButtonSpec<'_>]) {
        let (actions, ids) = button_row(buttons, true);
        let tree = row(
            Gap::Medium,
            vec![
                Widget::styled(title.to_owned(), TextStyle::Strong),
                Widget::Fill,
                actions,
            ],
        );
        let laid = match self.trust_mark {
            Some(mark) => self.tree_with_mark(mark, &tree, &ids),
            None => self.lay(&tree, self.width, &ids),
        };
        self.header = Some(laid);
    }

    /// Shows `label` at the footer's left, where the note that more is below goes while the
    /// column scrolls.
    pub(crate) fn footer_label(&mut self, label: &str) {
        self.footer_label = Some(label.to_owned());
    }

    /// The bands' fills and bars for rows that start `body_top` below the panel's top, scrolled
    /// by `scroll`, clipped to the column between `body_top` and `bottom`, so a band whose rows
    /// are scrolled partly out of view shows the part in view. A band wholly out of view draws
    /// nothing.
    pub(super) fn band_commands(&self, body_top: f32, bottom: f32, scroll: f32) -> Vec<Command> {
        let pad = self.theme.length(LengthToken::SmallSpace) / 2.0;
        let bar = self.theme.length(LengthToken::SelectedRowMarkWidth);
        let border = self.theme.length(LengthToken::ThinLineWidth);
        let (left, right) = (
            self.frame.x + border,
            self.frame.x + self.frame.width - border,
        );
        let column = Rect {
            x: left,
            y: body_top,
            width: right - left,
            height: (bottom - body_top).max(0.0),
        };
        let mut commands = Vec::new();
        for band in &self.bands {
            let (Some(first), Some(last)) = (self.rows.get(band.first), self.rows.get(band.last))
            else {
                continue;
            };
            let top = body_top + first.top - scroll - pad;
            let end = body_top + last.top + last.laid.height - scroll + pad;
            if end <= body_top || top >= bottom {
                continue;
            }
            let mut drawn = Vec::new();
            if let Some(fill) = band.fill {
                drawn.push(fill_rect(fill, left, top, right - left, end - top));
            }
            drawn.push(fill_rect(band.accent, left, top, bar, end - top));
            commands.push(Command::Clip {
                offset: Point::new(0.0, 0.0),
                rect: column,
                commands: drawn,
            });
        }
        commands
    }

    /// How far right `laid`'s controls and words reach.
    fn content_right(&self, laid: &Laid) -> f32 {
        let controls = laid
            .controls
            .iter()
            .map(|(_, rect)| rect.x + rect.width)
            .fold(0.0, f32::max);
        let words = laid
            .commands
            .iter()
            .filter_map(text_run)
            .map(|(origin, run)| origin.x + self.measure.measure(&run).advance)
            .fold(0.0, f32::max);
        controls.max(words)
    }
}

/// Where `command` starts its text and the run it draws, if it draws text in pixels.
fn text_run(command: &Command) -> Option<(Point, Run<'_>)> {
    match command {
        Command::Text {
            origin,
            content,
            size: Length::Pixels(size),
            font,
            weight,
            ..
        } => Some((
            *origin,
            Run {
                content,
                size: *size,
                font: font.clone(),
                weight: *weight,
            },
        )),
        Command::Text { .. }
        | Command::FillRects { .. }
        | Command::FillTriangles { .. }
        | Command::Segments { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Shadow { .. }
        | Command::Clip { .. } => None,
    }
}

/// Whether `point` lies in `rect`, edges included.
pub(crate) fn contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x
        && point.x <= rect.x + rect.width
        && point.y >= rect.y
        && point.y <= rect.y + rect.height
}

/// A rectangle filled with `color`.
fn fill_rect(color: ColorToken, x: f32, y: f32, width: f32, height: f32) -> Command {
    Command::FillRects {
        color: Paint::Token(color),
        rects: vec![Rect {
            x,
            y,
            width,
            height,
        }],
    }
}

#[cfg(test)]
mod tests;
