//! Where the keyboard is on a panel: the ring around a control, the mark on a list's row, and how
//! to scroll to it.

use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Rect};
use achart_view::ControlId;

use super::card::outline;
use super::{Footer, Panel, Stop};

impl Panel<'_> {
    /// Draws a ring around `control` once it is in view, since Tab reached it.
    pub(crate) fn ring_around(&mut self, control: Option<ControlId>) {
        self.ringed = control;
    }

    /// Marks `item` as the one the keyboard is in once it is added: a fill with a bar at its left.
    pub(crate) fn mark_item(&mut self, item: Option<ControlId>) {
        self.marked_item = item;
    }

    /// Makes the rows added since the column had `start` of them the open question.
    pub(crate) fn question(&mut self, start: usize) {
        self.question = self.rows.len().checked_sub(1).map(|last| (start, last));
    }

    /// The ring around the control Tab reached, if it is one of the `controls` in view.
    pub(super) fn ring(&self, controls: &[(ControlId, Rect)]) -> Option<Command> {
        let (_, rect) = controls.iter().find(|(id, _)| Some(*id) == self.ringed)?;
        // A theme may have no width for the ring, which still has to say what Enter presses.
        let width = if self.theme.length(LengthToken::FocusWidth) > 0.0 {
            LengthToken::FocusWidth
        } else {
            LengthToken::ThinLineWidth
        };
        let gap = self.theme.length(width);
        let around = Rect {
            x: rect.x - gap,
            y: rect.y - gap,
            width: rect.width + 2.0 * gap,
            height: rect.height + 2.0 * gap,
        };
        let radius = self.theme.length(LengthToken::SmallRadius);
        Some(outline(around, radius, (ColorToken::Focus.into(), width)))
    }

    /// Every control once, in the order Tab goes through them, with `footer`'s last, in a column
    /// `height` tall that can scroll `max_scroll` pixels.
    pub(super) fn stops(&self, footer: &Footer, height: f32, max_scroll: f32) -> Vec<Stop> {
        let rows = self.rows.iter().enumerate();
        let rows = rows.map(|(index, row)| (Some(index), &row.laid));
        let toast = self.toast.iter().map(|toast| &toast.laid);
        let below = toast.chain([&footer.buttons]).map(|laid| (None, laid));
        let mut stops: Vec<Stop> = Vec::new();
        for (index, laid) in self
            .header
            .iter()
            .map(|laid| (None, laid))
            .chain(rows)
            .chain(below)
        {
            for &(control, _) in &laid.controls {
                if !stops.iter().any(|stop| stop.control == control) {
                    let scroll = index.and_then(|index| self.scroll_to(index, height, max_scroll));
                    stops.push(Stop { control, scroll });
                }
            }
        }
        stops
    }

    /// How far a column `height` tall that can scroll `max_scroll` pixels has to scroll to show the
    /// whole of row `index`, moving no more than it must. The space around the row and, for the
    /// first row with a control, all that is above it come with it if they fit.
    fn scroll_to(&self, index: usize, height: f32, max_scroll: f32) -> Option<f32> {
        let row = self.rows.get(index)?;
        let first = self
            .rows
            .iter()
            .position(|row| !row.laid.controls.is_empty());
        let pad = self.row_pad();
        let top = if first == Some(index) {
            0.0
        } else {
            row.top - pad
        };
        let end = row.top + row.laid.height;
        let scroll = self.scroll.max(end + pad - height).min(top);
        // The row itself is in view even if what comes with it isn't.
        Some(scroll.max(end - height).min(max_scroll).max(0.0))
    }

    /// How far a column `height` tall that can scroll `max_scroll` pixels has to scroll to show the
    /// open question, moving no more than it must, or its top if it is taller.
    pub(super) fn question_scroll(&self, height: f32, max_scroll: f32) -> Option<f32> {
        let (first, last) = self.question?;
        let (first, last) = (self.rows.get(first)?, self.rows.get(last)?);
        let pad = self.row_pad();
        let end = last.top + last.laid.height + pad;
        let scroll = self.scroll.max(end - height).min(first.top - pad);
        Some(scroll.min(max_scroll).max(0.0))
    }
}

#[cfg(test)]
mod tests;
