//! Lines with a server's name or a plugin's id, broken so that no line reads as another name.
//!
//! Broken anywhere, `shop.example.com` can leave `example.com` on a line of its own, and a plugin
//! picks the names it asks for. A name breaks before a dot if it can, and its next line starts
//! further in. A line that a name goes on after ends with "…", and one that starts inside a part of
//! it starts with "…" too.

use achart_draw::text::Run;
use achart_draw::theme::{FontToken, LengthToken, WeightToken};
use achart_ui::{TextStyle, Widget};

use super::{Laid, Panel, translated};

/// What is between a part of a text and the part before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Joint {
    /// A space, which is left out where the line breaks.
    Space,
    /// Nothing, before a dot of a name.
    Dot,
    /// Nothing, after a hyphen or inside a word. A line that starts here starts with "…".
    Inside,
}

impl Panel<'_> {
    /// Adds `text`, a secondary line with a server, a key or a topic in it, in line with
    /// [`detail`](Self::detail)'s.
    pub(crate) fn name_detail(&mut self, text: &str) {
        let (style, left) = if self.is_card {
            (TextStyle::Small, self.row_left())
        } else {
            (TextStyle::Muted, self.indent())
        };
        self.name_row(text, style, left);
    }

    /// Adds `text`, such as a server's name, as small text under the row it belongs to, further
    /// in than that row.
    pub(crate) fn sub_name(&mut self, text: &str) {
        let left = self.row_left() + self.theme.length(LengthToken::MediumSpace);
        self.name_row(text, TextStyle::Small, left);
    }

    /// Adds a plugin's id, small and in `font.mono`.
    pub(crate) fn id(&mut self, id: &str) {
        self.name_row(id, TextStyle::Code, self.row_left());
    }

    /// Adds `text` as one row, `left` pixels in, which shows whole or not at all.
    fn name_row(&mut self, text: &str, style: TextStyle, left: f32) {
        let width = (self.width - left).max(0.0);
        let space = |token| self.theme.length(token);
        let hang = space(LengthToken::MediumSpace) + space(LengthToken::SmallSpace);
        let lines = broken(text, (width, width - hang), |part| {
            self.name_width(part, style)
        });
        let mut whole = Laid {
            commands: Vec::new(),
            controls: Vec::new(),
            height: 0.0,
            overflows: false,
        };
        let mut indent = 0.0;
        for line in lines {
            let laid = self.lay(&Widget::styled(line, style), width - indent, &[]);
            let commands = translated(laid.commands, left + indent, whole.height);
            whole.commands.extend(commands);
            whole.height += laid.height;
            whole.overflows |= laid.overflows;
            indent = hang;
        }
        self.push_row(whole, 0.0);
    }

    /// How wide `text` is on one line in `style`, one of the styles of this file's rows.
    fn name_width(&self, text: &str, style: TextStyle) -> f32 {
        let size = if style == TextStyle::Muted {
            LengthToken::TextMd
        } else {
            LengthToken::TextSm
        };
        let font = if style == TextStyle::Code {
            FontToken::Mono
        } else {
            FontToken::Ui
        };
        let run = Run {
            content: text,
            size: self.theme.length(size),
            font: font.into(),
            weight: WeightToken::Text.into(),
        };
        self.measure.measure(&run).advance
    }
}

/// The lines of `text`: the first no wider than `first` pixels and the others than `next`, as
/// `measure` gives a line's width. They break at spaces and before dots. A part between two dots
/// that is wider than a line breaks after its hyphens too, and a part of that which still is
/// breaks where it has to. A break inside a name shows as "…" at the end of its line, and also at
/// the start of the next one if that doesn't start with a dot.
fn broken(text: &str, (first, next): (f32, f32), measure: impl Fn(&str) -> f32) -> Vec<String> {
    if measure(text) <= first {
        return vec![text.to_owned()];
    }
    let parts = parts(text, next.min(first), &measure);
    let mut lines = Vec::new();
    let mut line = String::new();
    for (index, &(joint, part)) in parts.iter().enumerate() {
        if line.is_empty() {
            line.push_str(part);
            continue;
        }
        let space = if joint == Joint::Space { " " } else { "" };
        let longer = format!("{line}{space}{part}");
        let width = if lines.is_empty() { first } else { next };
        let after = parts.iter().skip(index + 1);
        let rest: String = after
            .take_while(|(joint, _)| *joint != Joint::Space)
            .map(|&(_, part)| part)
            .collect();
        // The rest of the name can be narrower than the "…" in its place.
        let fits = |end: &str| measure(&format!("{longer}{end}")) <= width;
        if fits(&rest) || fits("…") {
            line = longer;
            continue;
        }
        if joint != Joint::Space {
            line.push('…');
        }
        lines.push(line);
        let mark = if joint == Joint::Inside { "…" } else { "" };
        line = format!("{mark}{part}");
    }
    lines.push(line);
    lines
}

/// The parts of `text` between which a line may break. Each fits in `width` with the "…" it may
/// need around it, unless it is one character.
fn parts<'a>(text: &'a str, width: f32, measure: &impl Fn(&str) -> f32) -> Vec<(Joint, &'a str)> {
    let mut parts = Vec::new();
    for word in text.split_whitespace() {
        if measure(word) <= width {
            parts.push((Joint::Space, word));
            continue;
        }
        let mut joint = Joint::Space;
        for label in split_before_dots(word) {
            if measure(&format!("{label}…")) <= width {
                parts.push((joint, label));
            } else {
                for part in label.split_inclusive('-') {
                    cut(part, (joint, width), measure, &mut parts);
                    joint = Joint::Inside;
                }
            }
            joint = Joint::Dot;
        }
    }
    parts
}

/// `word` split before each dot that has something on both sides, so a sentence keeps its last.
fn split_before_dots(word: &str) -> Vec<&str> {
    let mut labels = Vec::new();
    let mut rest = word;
    while let Some(dot) = rest
        .char_indices()
        .skip(1)
        .find(|&(at, c)| c == '.' && at + 1 < rest.len())
        .map(|(at, _)| at)
    {
        let (label, after) = rest.split_at(dot);
        labels.push(label);
        rest = after;
    }
    labels.push(rest);
    labels
}

/// Adds `part` to `parts`, after `joint`, in pieces that fit in `width` with a "…" at each end where
/// a line may break.
fn cut<'a>(
    part: &'a str,
    (mut joint, width): (Joint, f32),
    measure: &impl Fn(&str) -> f32,
    parts: &mut Vec<(Joint, &'a str)>,
) {
    let mut rest = part;
    loop {
        let mark = if joint == Joint::Inside { "…" } else { "" };
        let fits = |piece: &str| measure(&format!("{mark}{piece}…")) <= width;
        if fits(rest) {
            break;
        }
        let ends: Vec<usize> = rest.char_indices().map(|(at, _)| at).skip(1).collect();
        let fitting = ends.partition_point(|&end| fits(rest.get(..end).unwrap_or_default()));
        let Some(&end) = ends.get(fitting.saturating_sub(1)) else {
            break;
        };
        let (piece, after) = rest.split_at(end);
        parts.push((joint, piece));
        joint = Joint::Inside;
        rest = after;
    }
    parts.push((joint, rest));
}

#[cfg(test)]
mod tests;
