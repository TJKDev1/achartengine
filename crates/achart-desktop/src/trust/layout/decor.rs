//! Drawing `achart-ui` lacks, added over the widgets a row already drew (achart-app #74, #724):
//! tags, bold words, a button filled with a colour, a dot before a list item, a link, bands
//! behind groups of rows, and buttons in the pinned heading.
//!
//! Each `Panel` method here that edits a row edits the row added last.

use achart_draw::text::Run;
use achart_draw::theme::{ColorToken, LengthToken, WeightToken};
use achart_draw::{Command, Dash, Length, Paint, Point, Rect, Stroke, Weight};
use achart_ui::{Gap, TextStyle, Widget};
use achart_view::ControlId;

use super::{Laid, Panel, Tree, button_row, row, translated};

/// How far below the baseline a link's underline sits, as a share of its font size: below the
/// letters' feet and above most descenders.
const UNDERLINE_DROP: f32 = 0.15;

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
    /// that scrolls: its words in `ink`, `strong` among them in bold, on `fill` as wide as they
    /// are.
    pub(crate) fn toast(
        &mut self,
        tree: &Tree,
        ids: &[ControlId],
        (fill, ink): (ColorToken, ColorToken),
        strong_word: &str,
    ) {
        let mut laid = self.lay(tree, self.width, ids);
        strong(&mut laid, strong_word);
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

    /// Outlines the words `tags` as tags where they end the row's text, before its buttons.
    ///
    /// The words are matched from the end of the row's text outside its buttons, so a name or
    /// a kind earlier in the row that reads like a tag isn't outlined.
    pub(crate) fn tag_texts(&mut self, tags: &[&str]) {
        let pad_x = self.theme.length(LengthToken::SmallSpace);
        let pad_y = pad_x / 2.0;
        let measure = self.measure;
        let Some(row) = self.rows.last_mut() else {
            return;
        };
        let controls = &row.laid.controls;
        let words: Vec<(Point, Run<'_>)> = row
            .laid
            .commands
            .iter()
            .filter_map(text_run)
            .filter(|(origin, _)| !controls.iter().any(|(_, rect)| contains(*rect, *origin)))
            .collect();
        let tail = words.len().saturating_sub(tags.len());
        let Some(ending) = words.get(tail..) else {
            return;
        };
        let matches = ending.len() == tags.len()
            && ending
                .iter()
                .zip(tags)
                .all(|((_, run), tag)| run.content == *tag);
        if !matches || tags.is_empty() {
            return;
        }
        let outlines = ending
            .iter()
            .map(|(origin, run)| {
                let metrics = measure.measure(run);
                Rect {
                    x: origin.x - pad_x,
                    y: origin.y - metrics.ascent - pad_y,
                    width: metrics.advance + 2.0 * pad_x,
                    height: metrics.height() + 2.0 * pad_y,
                }
            })
            .collect();
        row.laid.commands.push(Command::StrokeRects {
            stroke: Stroke {
                color: Paint::Token(ColorToken::Border),
                width: Length::Token(LengthToken::ThinLineWidth),
                dash: Dash::SOLID,
            },
            rects: outlines,
        });
    }

    /// Draws the first word of the row that reads `text` in `weight.strong`, so a field or a
    /// button later in the row that happens to read the same keeps its weight.
    pub(crate) fn strong_text(&mut self, text: &str) {
        if let Some(row) = self.rows.last_mut() {
            strong(&mut row.laid, text);
        }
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

    /// Fills button `id` of the row with `fill` and draws its label over it in `ink`, for a
    /// colour `achart-ui`'s buttons don't have. Does nothing while the button is disabled, so it
    /// keeps `achart-ui`'s disabled look.
    pub(crate) fn fill_button(&mut self, id: ControlId, fill: ColorToken, ink: ColorToken) {
        let Some(row) = self.rows.last_mut() else {
            return;
        };
        let Some(&(_, rect)) = row.laid.controls.iter().find(|(control, _)| *control == id) else {
            return;
        };
        let labels: Vec<Command> = row
            .laid
            .commands
            .iter()
            .filter(|command| text_run(command).is_some_and(|(origin, _)| contains(rect, origin)))
            .cloned()
            .map(|mut label| {
                if let Command::Text { color, .. } = &mut label {
                    *color = Paint::Token(ink);
                }
                label
            })
            .collect();
        row.laid.commands.push(Command::FillRects {
            color: Paint::Token(fill),
            rects: vec![rect],
        });
        row.laid.commands.extend(labels);
    }

    /// Adds a row of `text` with a dot in `dot` before it, as a list item.
    pub(crate) fn bullet(&mut self, text: &str, dot: ColorToken) {
        let font = self.theme.length(LengthToken::TextMd);
        let size = (font * 0.4).round();
        let gap = self.theme.length(LengthToken::SmallSpace) * 2.0;
        let tree: Tree = Widget::styled(text.to_owned(), TextStyle::Body);
        let width = (self.width - size - gap).max(0.0);
        let mut laid = self.lay(&tree, width, &[]);
        laid.commands = translated(laid.commands, size + gap, 0.0);
        let baseline = laid
            .commands
            .iter()
            .find_map(text_run)
            .map_or(font, |(origin, _)| origin.y);
        // The dot sits on the middle of the first line's small letters, about a third of the
        // font size above the baseline.
        let centre = baseline - font * 0.3;
        laid.commands.insert(
            0,
            Command::FillRects {
                color: Paint::Token(dot),
                rects: vec![Rect {
                    x: 0.0,
                    y: centre - size / 2.0,
                    width: size,
                    height: size,
                }],
            },
        );
        self.push_row(laid);
    }

    /// The pinned heading: `title` in bold, then `buttons` at the right, with the trust mark
    /// before the title when one is set.
    pub(crate) fn heading_with_buttons(&mut self, title: &str, buttons: &[super::ButtonSpec<'_>]) {
        let (actions, ids) = button_row(buttons, true);
        let tree = row(
            Gap::Medium,
            vec![Widget::text(title.to_owned()), Widget::Fill, actions],
        );
        let mut laid = match self.trust_mark {
            Some(mark) => self.tree_with_mark(mark, &tree, &ids),
            None => self.lay(&tree, self.width, &ids),
        };
        strong(&mut laid, title);
        self.header = Some(laid);
    }

    /// Shows `label` at the footer's left, where the note that more is below goes while the
    /// column scrolls.
    pub(crate) fn footer_label(&mut self, label: &str) {
        self.footer_label = Some(label.to_owned());
    }

    /// Underlines the label of each of `links`' buttons in `laid`.
    pub(super) fn underline(&self, laid: &mut Laid, links: &[ControlId]) {
        let buttons: Vec<Rect> = laid
            .controls
            .iter()
            .filter(|(id, _)| links.contains(id))
            .map(|(_, rect)| *rect)
            .collect();
        let segments: Vec<[Point; 2]> = laid
            .commands
            .iter()
            .filter_map(text_run)
            .filter(|(origin, _)| buttons.iter().any(|rect| contains(*rect, *origin)))
            .map(|(origin, run)| {
                let y = origin.y + run.size * UNDERLINE_DROP;
                let end = origin.x + self.measure.measure(&run).advance;
                [Point::new(origin.x, y), Point::new(end, y)]
            })
            .collect();
        if !segments.is_empty() {
            laid.commands.push(Command::Segments {
                stroke: Stroke {
                    color: Paint::Token(ColorToken::Text),
                    width: Length::Token(LengthToken::ThinLineWidth),
                    dash: Dash::SOLID,
                },
                segments,
            });
        }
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

    /// Draws every word of the row in `weight.strong`, however it wrapped.
    pub(crate) fn strong_row(&mut self) {
        let Some(row) = self.rows.last_mut() else {
            return;
        };
        for command in &mut row.laid.commands {
            if let Command::Text { weight, .. } = command {
                *weight = Weight::Token(WeightToken::Strong);
            }
        }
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

/// Draws the first word of `laid` that reads `text` in `weight.strong`.
fn strong(laid: &mut Laid, text: &str) {
    let first = laid.commands.iter_mut().find_map(|command| match command {
        Command::Text {
            content, weight, ..
        } if content == text => Some(weight),
        Command::Text { .. }
        | Command::FillRects { .. }
        | Command::FillTriangles { .. }
        | Command::Segments { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Shadow { .. }
        | Command::Clip { .. } => None,
    });
    if let Some(weight) = first {
        *weight = Weight::Token(WeightToken::Strong);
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
                font: *font,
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
