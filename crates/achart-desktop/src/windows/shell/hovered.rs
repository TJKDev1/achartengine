//! The chart under the pointer, which a View names to the shell (#1128, ADR 0064).

use achart_core::ChartId;
use achart_draw::Point;
use achart_draw::input::{Input, Modifiers, PointerAction, PointerEvent};
use winit::dpi::LogicalSize;

use super::super::{ChartWindow, WindowKey, Windows, hit_divider};
use crate::{DesktopError, Host};

impl Windows {
    /// Takes the pointer off the window `key`, of `size`, as if it had moved out of it, and returns
    /// whether the windows should draw again. The crosshair goes, the shell's next View names no
    /// chart under the pointer, a panel hears that the pointer left it, and a drag ends. A window
    /// that isn't open changes nothing.
    ///
    /// Call it once for each window whose pointer goes to something above it:
    ///
    /// - the command palette opens ([`PaletteLayer::open`](crate::PaletteLayer::open)),
    /// - or a dialog ([`Dialogs`](crate::Dialogs)), a trust screen, a menu or a screen of the app
    ///   starts to take the pointer.
    ///
    /// From then on [`input`](Self::input) hears nothing of the pointer, so the last chart would
    /// stay marked, also once the layer has closed. The next pointer event that reaches `input`
    /// marks the chart under it again, so closing the layer needs no call.
    ///
    /// # Errors
    ///
    /// As [`input`](Self::input).
    pub fn leave_pointer(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        size: LogicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        let left = Input::Pointer(PointerEvent {
            action: PointerAction::Left,
            point: Point::new(0.0, 0.0),
            modifiers: Modifiers::NONE,
        });
        let routed = self.input(host, key, &left, size)?;
        // A drawing in progress takes the event before the chart under it hears of it.
        let content = self.leave_content_hover(host, (key, size), Modifiers::NONE);
        Ok(routed.redraw || content)
    }

    /// Whether the user drags something in the window `key`: from a chart, a panel or the shell, a
    /// divider, or a drawing.
    pub(in crate::windows) fn is_dragging(&self, host: &Host, key: WindowKey) -> bool {
        self.open.get(&key).is_some_and(|window| {
            window.panel_state.captured.is_some()
                || window.divider_drag.is_some()
                || window.views.keys().any(|&id| host.drawing_captured(id))
        })
    }

    /// Notes which chart of the window `key` the pointer is over after `event`, and returns whether
    /// that changed, so the shell gets a View. `was_dragging` says whether the user was
    /// [dragging](Self::is_dragging) before the event. While that goes on, nothing changes, unless
    /// the pointer leaves the window.
    ///
    /// Only a pointer's events come here. A key, the wheel and a finger don't move the pointer.
    pub(in crate::windows) fn follow_hovered(
        &mut self,
        host: &Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        event: &PointerEvent,
        was_dragging: bool,
    ) -> bool {
        let left = event.action == PointerAction::Left;
        if !left && was_dragging && self.is_dragging(host, key) {
            return false;
        }
        let Some(window) = self.open.get_mut(&key) else {
            return false;
        };
        let now = window.chart_under(host, event, size);
        let before = std::mem::replace(&mut window.panel_state.shell.hovered, now);
        before != now
    }
}

impl ChartWindow {
    /// The chart under the pointer after `event`, whatever is being dragged.
    fn chart_under(
        &self,
        host: &Host,
        event: &PointerEvent,
        size: LogicalSize<u32>,
    ) -> Option<ChartId> {
        // Without a shell that arranges the window, nobody is told.
        self.arranged()?;
        let state = &self.panel_state;
        if event.action == PointerAction::Left || state.hidden_marks.covers(event.point) {
            return None;
        }
        // `hit_divider` answers only for a move and a primary press, and a release or another
        // button can be over a divider too.
        let resting = PointerEvent {
            action: PointerAction::Moved,
            ..*event
        };
        if hit_divider(self, &resting, size).is_some() || !self.is_over_charts(host, event.point) {
            return None;
        }
        self.chart_at(event.point, size).map(|(chart, _)| chart)
    }
}
