//! Where the app draws a question about what a panel requested (ADR 0105).

use achart_core::NodeId;
use achart_draw::Rect;

use super::{has_area, moved};
use crate::{PanelOrder, WindowKey, Windows};

/// Where a panel is and where its control is in it, from [`Windows::panel_anchor`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelAnchor {
    /// The window that shows the panel.
    pub window: WindowKey,
    /// The panel's area, in the window's pixels.
    pub panel: Rect,
    /// The part of the control the plugin named that lies in the panel's area, in the window's
    /// pixels. `None` if it named none or no part of it does. The plugin chose it, so a question
    /// drawn beside it may still lie anywhere on the panel.
    pub control: Option<Rect>,
}

impl Windows {
    /// Where to draw a question about `order`, or `None` if no window shows its panel now. No
    /// panel hears where the app drew it.
    ///
    /// Ask once, when the question opens, and leave it there while the panel moves or resizes: a
    /// button that moves under the pointer may be pressed by mistake. If the app does move it, take
    /// another [`press_mark`](crate::Host::press_mark), as if it had just opened.
    #[must_use]
    pub fn panel_anchor(&self, order: &PanelOrder) -> Option<PanelAnchor> {
        let window = self.panel_window(order.panel)?;
        let panel = self.shown_area(window, order.panel)?;
        let within = order.anchor.and_then(|control| cut(control, panel));
        Some(PanelAnchor {
            window,
            panel,
            control: within.map(|control| moved(control, panel)),
        })
    }

    fn shown_area(&self, window: WindowKey, panel: NodeId) -> Option<Rect> {
        let shown = self.window(window)?.shown_panels();
        let placed = shown.into_iter().find(|placed| placed.node == panel)?;
        Some(placed.area)
    }
}

/// The part of `control` that lies in a panel as large as `area`, both in the panel's pixels.
fn cut(control: Rect, area: Rect) -> Option<Rect> {
    let x = control.x.max(0.0);
    let y = control.y.max(0.0);
    let part = Rect {
        x,
        y,
        width: (control.x + control.width).min(area.width) - x,
        height: (control.y + control.height).min(area.height) - y,
    };
    has_area(part).then_some(part)
}

#[cfg(test)]
mod tests;
