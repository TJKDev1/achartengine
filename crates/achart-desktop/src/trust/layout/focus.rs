//! Where the keyboard is on a panel: the ring around a control, the mark on a list's row, and how
//! to scroll to it.

use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Rect};
use achart_view::ControlId;

use super::card::outline;
use super::{Footer, Laid, Panel};

impl Panel<'_> {
    /// Gives `control` the keyboard, and draws a ring around `ringed`.
    pub(crate) fn focus(&mut self, control: Option<ControlId>, ringed: Option<ControlId>) {
        self.focus = control;
        self.ringed = ringed;
    }

    /// Marks `item` as the one with the keyboard once it is added: a fill with a bar at its left.
    pub(crate) fn focus_item(&mut self, item: Option<ControlId>) {
        self.focused_item = item;
    }

    /// The ring around the control with the keyboard, if it is one of the `controls` in view.
    pub(super) fn ring(&self, controls: &[(ControlId, Rect)]) -> Option<Command> {
        let (_, rect) = controls.iter().find(|(id, _)| Some(*id) == self.ringed)?;
        let gap = self.theme.length(LengthToken::FocusWidth);
        let around = Rect {
            x: rect.x - gap,
            y: rect.y - gap,
            width: rect.width + 2.0 * gap,
            height: rect.height + 2.0 * gap,
        };
        let radius = self.theme.length(LengthToken::SmallRadius);
        let look = (ColorToken::Focus.into(), LengthToken::FocusWidth);
        Some(outline(around, radius, look))
    }

    /// Every control once, in the order Tab goes through them, with `footer`'s last.
    pub(super) fn order(&self, footer: &Footer) -> Vec<ControlId> {
        let rows = self.rows.iter().map(|row| &row.laid);
        let laid = self.header.iter().chain(rows);
        let toast = self.toast.iter().map(|toast| &toast.laid);
        let mut order = Vec::new();
        for &(id, _) in laid
            .chain(toast)
            .chain([&footer.buttons])
            .flat_map(|laid| &laid.controls)
        {
            if !order.contains(&id) {
                order.push(id);
            }
        }
        order
    }

    /// How far a column `height` tall that can scroll `max_scroll` pixels has to scroll to show the
    /// whole row with the keyboard, moving no more than it must. The first row with a control has
    /// the column's top with it.
    pub(super) fn focus_scroll(&self, height: f32, max_scroll: f32) -> Option<f32> {
        let has_focus = |laid: &Laid| laid.controls.iter().any(|&(id, _)| Some(id) == self.focus);
        let index = self.rows.iter().position(|row| has_focus(&row.laid))?;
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
        let bottom = row.top + row.laid.height + pad;
        let scroll = self.scroll.max(bottom - height).min(top);
        Some(scroll.min(max_scroll).max(0.0))
    }
}

#[cfg(test)]
mod tests;
