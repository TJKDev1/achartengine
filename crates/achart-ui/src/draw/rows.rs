//! The palette's row grid, `icon · text + hint · end · chevron`, which a list draws for the
//! parts [`Rows::parts`](crate::Rows::parts) gives, behind the `row-parts` feature.

use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use achart_draw::theme::{ColorToken, LengthToken, WeightToken};
use achart_draw::{Command, Point, Rect, raise};

use super::{Corners, Painter, RowLook, stroke};
use crate::icon::CIRCLE;
use crate::layout::float;
use crate::widget::{CheckLook, Gap, List, MAX_WHY_WIDTH, RowEnd, RowParts};

/// The parts of the rows a list shows, read once, and the columns they need.
pub(super) struct RowGrid<'l> {
    first: usize,
    parts: Vec<RowParts<'l>>,
    columns: RowColumns,
}

impl<'l> RowGrid<'l> {
    /// The parts of `list`'s rows in `shown`. The columns depend on all of them.
    pub(super) fn of<M>(list: &'l List<'_, M>, shown: Range<usize>) -> Self {
        let first = shown.start;
        let parts: Vec<RowParts<'l>> = shown.map(|i| list.rows.parts(i)).collect();
        let columns = RowColumns::of(&parts);
        Self {
            first,
            parts,
            columns,
        }
    }

    /// Row `index`, one of those the grid read, with `content` as its text.
    pub(super) fn draw_row(
        &self,
        painter: &mut Painter<'_, '_>,
        (index, content): (usize, &str),
        rect: Rect,
        look: RowLook,
    ) {
        if let Some(parts) = index
            .checked_sub(self.first)
            .and_then(|at| self.parts.get(at))
        {
            painter.list_row(content, parts, rect, (look, self.columns));
        }
    }
}

/// Which of the row grid's optional columns a list keeps: an icon column when any row it shows
/// has an icon, and a chevron column when any has a chevron.
#[derive(Clone, Copy, Debug)]
struct RowColumns {
    icon: bool,
    chevron: bool,
}

impl RowColumns {
    fn of(parts: &[RowParts<'_>]) -> Self {
        Self {
            icon: parts.iter().any(|parts| parts.icon.is_some()),
            chevron: parts.iter().any(|parts| parts.chevron),
        }
    }
}

/// How much of its slot, `space.medium` wide, a row's on-dot fills, so it doesn't touch the
/// next part.
const DOT_FILL: f32 = 0.75;

impl Painter<'_, '_> {
    /// One list row on the grid `icon · text + hint · end · chevron`: the icon and chevron in
    /// the columns `look` keeps and the end's parts right-aligned, then the text and hint in
    /// what is left.
    fn list_row(
        &mut self,
        content: &str,
        parts: &RowParts<'_>,
        rect: Rect,
        (look, columns): (RowLook, RowColumns),
    ) {
        let (left, right) = self.row_edges(parts, rect, (look, columns));
        let mut text = Vec::new();
        let mut painter = Painter {
            ctx: self.ctx,
            look: self.look,
            out: &mut text,
        };
        let mut text_look = look;
        // A selected row keeps its own colour, which reads on its fill.
        if parts.muted && !look.selected {
            text_look.ink.0 = look.muted;
        }
        // `weight.label` is for names, and a muted row isn't one, selected or not.
        if parts.muted && look.ink.1 == WeightToken::Label {
            text_look.ink.1 = WeightToken::Text;
        }
        painter.row_text((content, &parts.hint), rect, left, text_look);
        if right < rect.x + rect.width - self.ctx.pad_x() {
            self.push(Command::Clip {
                offset: Point::new(0.0, 0.0),
                rect: Rect {
                    x: left,
                    width: (right - left).max(0.0),
                    ..rect
                },
                commands: text,
            });
        } else {
            // Nothing at the end to keep clear: the list's own clip is enough.
            self.out.extend(text);
        }
    }

    /// Draws a row's icon, chevron and end, and returns where its text may go, left to right.
    fn row_edges(
        &mut self,
        parts: &RowParts<'_>,
        rect: Rect,
        (look, columns): (RowLook, RowColumns),
    ) -> (f32, f32) {
        let gap = self.ctx.space(Gap::Medium);
        let side = self.ctx.line_height();
        let square = |x: f32| Rect {
            x,
            y: rect.y + (rect.height - side) / 2.0,
            width: side,
            height: side,
        };
        let mut left = rect.x + self.ctx.pad_x();
        if columns.icon {
            if let Some(icon) = parts.icon {
                let column = Rect {
                    x: left,
                    width: side,
                    ..rect
                };
                self.icon_in(icon, column, look.muted);
            }
            left += side + gap;
        }
        let mut right = rect.x + rect.width - self.ctx.pad_x();
        if columns.chevron {
            right -= side;
            if parts.chevron {
                self.chevron(square(right), look.muted);
            }
            right -= gap;
        }
        let end_width = self.row_end_width(parts, look.selected);
        if end_width > 0.0 {
            // A row too narrow for its end lets the end start at the text's edge, so the end
            // never covers the icon; the text then gets no room.
            let start = (right - end_width).max(left);
            self.row_end(parts, rect, start, look);
            right = (start - gap).max(left);
        }
        // The badge yields to the text: it takes at most a third of what is left, and none
        // when that is narrower than a line is high.
        let room = (right - left) / 3.0;
        if !parts.why.is_empty() && room >= self.ctx.line_height() {
            // At most a third of the room, so it always fits between the text's edge and the end.
            let width = self.why_width(&parts.why).min(room);
            let start = right - width;
            let side = self.ctx.line_height();
            let badge = Rect {
                x: start,
                y: rect.y + (rect.height - side) / 2.0,
                width,
                height: side,
            };
            self.why_badge(&parts.why, badge, look.muted);
            right = (start - gap).max(left);
        }
        (left, right)
    }

    /// How wide a why badge is: its text in `size.text-xs` with a small space each side, at most
    /// [`MAX_WHY_WIDTH`].
    fn why_width(&self, why: &str) -> f32 {
        let text = self.key_label_advance(why) + 2.0 * self.ctx.space(Gap::Small);
        text.min(MAX_WHY_WIDTH)
    }

    /// A why badge in `badge`: an outline in `color.divider` round its text in `muted`, which is
    /// cut at the badge's edge.
    fn why_badge(&mut self, why: &str, badge: Rect, muted: ColorToken) {
        if badge.width <= 0.0 {
            return;
        }
        self.control_edge(ColorToken::Divider, badge, Corners::All);
        let mut label = Vec::new();
        let mut painter = Painter {
            ctx: self.ctx,
            look: self.look,
            out: &mut label,
        };
        let start = badge.x + self.ctx.space(Gap::Small);
        painter.sized_label(
            why,
            badge,
            start,
            (LengthToken::TextXs, (muted, WeightToken::Text)),
        );
        self.push(Command::Clip {
            offset: Point::new(0.0, 0.0),
            rect: badge,
            commands: label,
        });
    }

    /// How wide a row's end is: its parts and the gaps between them.
    fn row_end_width(&self, parts: &RowParts<'_>, selected: bool) -> f32 {
        let gap = self.ctx.space(Gap::Medium);
        let widths: Vec<f32> = parts
            .end
            .iter()
            .filter_map(|part| self.end_part_width(part, selected))
            .collect();
        let count = float(widths.len());
        widths.iter().sum::<f32>() + gap * (count - 1.0).max(0.0)
    }

    /// How wide one end part is, or `None` when it draws nothing: text shown only on the
    /// selected row when the row isn't selected, or no keys.
    fn end_part_width(&self, part: &RowEnd<'_>, selected: bool) -> Option<f32> {
        match part {
            RowEnd::Text(text) | RowEnd::Change { text, .. } => Some(self.small_advance(text)),
            RowEnd::Selected(text) => selected.then(|| self.small_advance(text)),
            RowEnd::Keys(keys) if keys.is_empty() => None,
            RowEnd::Keys(keys) => Some(self.ctx.key_caps_width(keys)),
            RowEnd::Dot(on) => on.then(|| self.ctx.space(Gap::Medium)),
            RowEnd::Switch(_) => Some(self.ctx.mark_width(CheckLook::Switch)),
        }
    }

    fn small_advance(&self, text: &str) -> f32 {
        self.ctx
            .measure_run(text, LengthToken::TextSm, WeightToken::Text)
            .advance
    }

    /// A row's end parts, left to right from `x`.
    fn row_end(&mut self, parts: &RowParts<'_>, rect: Rect, mut x: f32, look: RowLook) {
        let gap = self.ctx.space(Gap::Medium);
        let muted = (look.muted, WeightToken::Text);
        for part in &parts.end {
            let Some(width) = self.end_part_width(part, look.selected) else {
                continue;
            };
            match part {
                RowEnd::Text(text) | RowEnd::Selected(text) => {
                    self.sized_label(text, rect, x, (LengthToken::TextSm, muted));
                }
                RowEnd::Change { text, rising } => {
                    let color = match (rising, look.selected) {
                        (Some(true), false) => ColorToken::UpText,
                        (Some(true), true) => ColorToken::SelectedRowUp,
                        (Some(false), false) => ColorToken::DownText,
                        (Some(false), true) => ColorToken::SelectedRowDown,
                        (None, _) => look.muted,
                    };
                    self.sized_label(
                        text,
                        rect,
                        x,
                        (LengthToken::TextSm, (color, WeightToken::Text)),
                    );
                }
                RowEnd::Keys(keys) => self.key_caps(keys, rect, x, look.muted),
                RowEnd::Dot(_) => {
                    let centre = Point::new(x + width / 2.0, rect.y + rect.height / 2.0);
                    self.push(dot(centre, width * DOT_FILL, look.ink.0));
                }
                RowEnd::Switch(on) => {
                    let side = self.ctx.mark_side();
                    let track = Rect {
                        x,
                        y: rect.y + (rect.height - side) / 2.0,
                        width,
                        height: side,
                    };
                    let start = self.out.len();
                    self.switch(track, *on, true);
                    // The selected row's fill stands apart from the list's own surface, by a step in
                    // dark mode, so the outline needs the contrast of the next step.
                    if look.selected
                        && let Some(switch) = self.out.get_mut(start..)
                    {
                        raise(switch, 1);
                    }
                }
            }
            x += width + gap;
        }
    }

    /// A `›` half as tall as `square`, centred in it.
    fn chevron(&mut self, square: Rect, color: ColorToken) {
        let centre = Point::new(
            square.x + square.width / 2.0,
            square.y + square.height / 2.0,
        );
        let half_height = square.height / 4.0;
        let half_width = half_height / 2.0;
        self.push(Command::Polyline {
            stroke: stroke(color, LengthToken::ThinLineWidth),
            points: vec![
                Point::new(centre.x - half_width, centre.y - half_height),
                Point::new(centre.x + half_width, centre.y),
                Point::new(centre.x - half_width, centre.y + half_height),
            ],
        });
    }
}

/// A filled dot of `diameter` in `color`, centred on `centre`: a fan of triangles round the
/// unit circle.
fn dot(centre: Point, diameter: f32, color: ColorToken) -> Command {
    let radius = diameter / 2.0;
    let at = |(cos, sin): &(f32, f32)| Point::new(centre.x + radius * cos, centre.y + radius * sin);
    let triangles = CIRCLE
        .windows(2)
        .filter_map(|pair| match pair {
            [a, b] => Some([centre, at(a), at(b)]),
            _ => None,
        })
        .collect();
    Command::FillTriangles {
        color: color.into(),
        triangles,
    }
}
