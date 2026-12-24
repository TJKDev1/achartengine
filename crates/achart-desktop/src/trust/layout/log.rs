//! The log box of a card: a plugin's newest lines in an area that scrolls on its own.
//!
//! The box lays out only the lines it shows. It remembers where it is by the line at its bottom
//! edge, so what the user reads stays in place while the plugin logs more, and a plugin that logs
//! a lot makes no draw slower.

use std::collections::VecDeque;

use achart_draw::text::Run;
use achart_draw::theme::{ColorToken, FontToken, LengthToken, WeightToken};
use achart_draw::{Command, Paint, Point, Rect};
use achart_ui::{TextStyle, Widget};

use super::{Laid, Panel, clipped, fill, translated};

/// How many lines of text the box shows at most. The half line at its top says that there is more
/// above.
const SHOWN_LINES: f32 = 7.5;
/// The largest part of the card's greatest height the box takes, so that a low window has room for
/// the rest of the page.
const MOST_OF_CARD: f32 = 0.4;
/// The most bytes of a message the box shows. A plugin's message can have 64 KiB, and measuring
/// one on each draw would hold up the page's buttons.
const SHOWN_BYTES: usize = 400;

/// A line of the log box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LogRow {
    /// The line's number, which rises from each line to the next.
    pub(crate) number: u64,
    /// When it was written, or empty if the log has no clock.
    pub(crate) time: String,
    /// How much it matters, or that it is the app's, in a word.
    pub(crate) word: &'static str,
    /// The colour of `word`.
    pub(crate) ink: ColorToken,
    /// What it says. The box shows the start of a long one.
    pub(crate) message: String,
    /// Whether the app wrote it. The app's lines are bold on a fill and a plugin's in the
    /// monospace font, so a plugin can't write one that looks like the app's.
    pub(crate) from_app: bool,
}

/// Where a box that doesn't follow the newest line is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LogAt {
    /// The number of the line at the box's bottom edge.
    line: u64,
    /// How many pixels of that line are below the edge.
    below: f32,
}

/// Where a screen's log box is, and where its lines are in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LogPlace {
    pub(crate) rect: Rect,
    /// Where the box is scrolled to, or `None` at the newest line, which it then follows.
    pub(crate) at: Option<LogAt>,
}

/// The columns of the log box: where each starts and how wide the message is.
#[derive(Clone, Copy)]
struct Columns {
    time: f32,
    word: f32,
    message: f32,
    message_width: f32,
}

/// The lines of the box that are laid out, from the `first` of the log's to the `last`.
struct Shown {
    laid: VecDeque<Laid>,
    first: usize,
    last: usize,
    /// How many pixels of the last are below the box's bottom edge.
    below: f32,
}

impl Shown {
    fn height(&self) -> f32 {
        self.laid.iter().map(|laid| laid.height).sum()
    }

    /// How many pixels at the top of a box of `room` have no line, or less than zero if the lines
    /// reach past it.
    fn lacking(&self, room: f32) -> f32 {
        room + self.below - self.height()
    }
}

impl Panel<'_> {
    /// Adds a box with `lines`, oldest first, scrolled to `at` and from there `by` pixels up, or
    /// down if that is negative.
    pub(crate) fn log(&mut self, lines: &[LogRow], at: Option<LogAt>, by: f32) {
        let pad = self.theme.length(LengthToken::SmallSpace);
        let line = self.lay_small("0", TextStyle::Small, self.width).height;
        let most = (MOST_OF_CARD * self.frame.height).min(SHOWN_LINES * line);
        let room = (most - 2.0 * pad).max(line);
        let columns = self.columns(lines, pad);
        let Some(shown) = self.shown_lines(lines, (at, by), room, columns) else {
            return;
        };
        let total = shown.height();
        let follows = shown.last + 1 == lines.len() && shown.below <= 0.0;
        let last = lines.get(shown.last).filter(|_| !follows);
        let at = last.map(|row| LogAt {
            line: row.number,
            below: shown.below,
        });
        let visible = total.min(room);
        let mut top = pad + visible + shown.below - total;
        let mut inside = Vec::new();
        for row in shown.laid {
            inside.extend(translated(row.commands, 0.0, top));
            top += row.height;
        }
        let height = visible + 2.0 * pad;
        let whole = Rect {
            x: 0.0,
            y: 0.0,
            width: self.width,
            height,
        };
        let mut commands = self.box_behind(whole);
        commands.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: Rect {
                y: pad,
                height: visible,
                ..whole
            },
            commands: inside,
        });
        self.log = Some((self.rows.len(), at));
        let laid = Laid {
            commands,
            controls: Vec::new(),
            height,
            overflows: columns.message_width <= 0.0,
        };
        self.push_row(laid, 0.0);
    }

    /// Lays out the lines that fill `room` pixels of the box, scrolled to `at` and from there `by`
    /// pixels up, or `None` if there are no lines. It stops at the oldest line and at the newest.
    fn shown_lines(
        &mut self,
        lines: &[LogRow],
        (at, by): (Option<LogAt>, f32),
        room: f32,
        columns: Columns,
    ) -> Option<Shown> {
        let (start, below) = place_of(lines, at)?;
        let mut shown = Shown {
            laid: VecDeque::from([self.log_row(lines.get(start)?, columns)]),
            first: start,
            last: start,
            below: below + by,
        };
        // Down to the line at the bottom edge.
        for _ in start..lines.len() {
            if !shown.below.is_sign_negative() {
                break;
            }
            self.lay_next(lines, &mut shown, columns);
        }
        // Or up to it, leaving out the lines below the edge, but never the log's oldest.
        for _ in lines {
            let lowest = shown.laid.back();
            let is_below = lowest.is_some_and(|laid| shown.below >= laid.height);
            if !is_below {
                break;
            }
            self.lay_previous(lines, &mut shown, columns);
            if shown.first == shown.last {
                break;
            }
            shown.below -= shown.laid.pop_back()?.height;
            shown.last -= 1;
        }
        shown.below = shown.below.max(0.0);
        for _ in lines {
            if shown.lacking(room) <= 0.0 {
                break;
            }
            self.lay_previous(lines, &mut shown, columns);
        }
        // At the oldest line, the ones after it fill the box.
        let lacking = shown.lacking(room).max(0.0);
        for _ in lines {
            if lacking <= shown.below {
                break;
            }
            self.lay_next(lines, &mut shown, columns);
        }
        shown.below = (shown.below - lacking).max(0.0);
        Some(shown)
    }

    /// Lays out the line after the last of `shown` too, if there is one, which moves the box's edge
    /// up from the end.
    fn lay_next(&mut self, lines: &[LogRow], shown: &mut Shown, columns: Columns) {
        let Some(row) = lines.get(shown.last + 1) else {
            return;
        };
        let laid = self.log_row(row, columns);
        shown.below += laid.height;
        shown.last += 1;
        shown.laid.push_back(laid);
    }

    /// Lays out the line before the first of `shown` too, if there is one.
    fn lay_previous(&mut self, lines: &[LogRow], shown: &mut Shown, columns: Columns) {
        let before = shown.first.checked_sub(1);
        let Some((index, row)) = before.and_then(|index| Some((index, lines.get(index)?))) else {
            return;
        };
        shown.first = index;
        shown.laid.push_front(self.log_row(row, columns));
    }

    /// Where the columns of `lines` start in a box with `pad` pixels at its sides. Every time is as
    /// wide as the next in the monospace font, and there are only a few words, so this measures
    /// no more for a long log.
    fn columns(&self, lines: &[LogRow], pad: f32) -> Columns {
        let gap = self.theme.length(LengthToken::MediumSpace);
        let time = pad + pad;
        let has_times = lines.iter().any(|row| !row.time.is_empty());
        let word = if has_times {
            time + self.log_width("00:00:00", false) + gap
        } else {
            time
        };
        let mut words: Vec<(&str, bool)> = Vec::new();
        for row in lines {
            if !words.contains(&(row.word, row.from_app)) {
                words.push((row.word, row.from_app));
            }
        }
        let widths = words
            .into_iter()
            .map(|(text, from_app)| self.log_width(text, from_app));
        let message = word + widths.fold(0.0, f32::max) + gap;
        Columns {
            time,
            word,
            message,
            message_width: self.width - message - pad,
        }
    }

    /// How wide `text` is on one line, as a word of the app's or of a plugin's.
    fn log_width(&self, text: &str, from_app: bool) -> f32 {
        let (font, weight) = if from_app {
            (FontToken::Ui, WeightToken::Strong)
        } else {
            (FontToken::Mono, WeightToken::Text)
        };
        let run = Run {
            content: text,
            size: self.theme.length(LengthToken::TextSm),
            font: font.into(),
            weight: weight.into(),
        };
        self.measure.measure(&run).advance.ceil()
    }

    /// `row` laid out across the box, as tall as its message. The message is clipped to its own
    /// place, since marks can stack on a letter and cover what the app wrote.
    fn log_row(&mut self, row: &LogRow, columns: Columns) -> Laid {
        let style = if row.from_app {
            TextStyle::SmallStrong
        } else {
            TextStyle::Code
        };
        let message = self.lay_small(&start_of(&row.message), style, columns.message_width);
        let message = clipped(message, columns.message_width.max(0.0));
        let time = self.lay_small(&row.time, TextStyle::Code, self.width);
        let word = self.lay_small(row.word, style, self.width);
        let mut commands = Vec::new();
        if row.from_app {
            let behind = Rect {
                x: 0.0,
                y: 0.0,
                width: self.width,
                height: message.height,
            };
            commands.push(fill(behind, ColorToken::Track));
        }
        commands.extend(translated(time.commands, columns.time, 0.0));
        commands.extend(translated(inked(word.commands, row.ink), columns.word, 0.0));
        let message_commands = inked(message.commands, ColorToken::Text);
        commands.extend(translated(message_commands, columns.message, 0.0));
        Laid {
            commands,
            controls: Vec::new(),
            height: message.height,
            overflows: false,
        }
    }

    fn lay_small(&mut self, text: &str, style: TextStyle, width: f32) -> Laid {
        self.lay(&Widget::styled(text.to_owned(), style), width.max(0.0), &[])
    }
}

/// The index in `lines` of the line at the bottom edge of a box at `at`, and how much of it is
/// below that, or `None` if there are no lines. A box whose line the log has dropped is at the
/// next one it still has: the log keeps the app's lines longer than a plugin's.
fn place_of(lines: &[LogRow], at: Option<LogAt>) -> Option<(usize, f32)> {
    let newest = lines.len().checked_sub(1)?;
    let Some(at) = at else {
        return Some((newest, 0.0));
    };
    let index = lines.partition_point(|row| row.number < at.line);
    let kept = lines.get(index).filter(|row| row.number == at.line);
    Some((index.min(newest), kept.map_or(0.0, |_| at.below)))
}

/// As much of `message` as the box shows, with "…" after it if that isn't all.
fn start_of(message: &str) -> String {
    let end = message.floor_char_boundary(SHOWN_BYTES);
    match message.get(..end) {
        Some(start) if end < message.len() => format!("{start}…"),
        Some(_) | None => message.to_owned(),
    }
}

/// `commands` with their words in `ink`.
fn inked(mut commands: Vec<Command>, ink: ColorToken) -> Vec<Command> {
    for command in &mut commands {
        if let Command::Text { color, .. } = command {
            *color = Paint::Token(ink);
        } else if let Command::Clip { commands, .. } = command {
            *commands = inked(std::mem::take(commands), ink);
        }
    }
    commands
}

#[cfg(test)]
mod tests;
