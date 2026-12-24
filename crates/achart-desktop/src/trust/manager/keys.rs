//! The keyboard in the plugin manager: which control has it, how the arrows and Tab move it, and
//! what Enter does (#921).
//!
//! In the list the arrows go from plugin to plugin and mark the row, and Tab goes through every
//! button, or through a question's answers while one is open. Nothing has the keyboard until one of
//! these keys is used, and a click takes it away.

use std::time::Duration;

use achart_draw::input::{Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, WheelDelta};
use achart_view::{ControlId, Target};

use super::super::layout::{Screen, scroll_by};
use super::bundled::{self, CANCEL, CONFIRM, UNDO, details_control};
use super::page::{ACT, Group};
use super::{
    ConfirmLevel, FIRST_ROW, Hovered, ManagerResponse, ManagerStage, ManagerWindow, PluginManager,
    row_ids,
};
use crate::DOUBLE_CLICK;

/// A plugin's row whose name or button has the keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FocusedRow {
    group: Group,
    /// Its place in the group.
    index: usize,
    /// The plugin's id.
    plugin: String,
    /// Whether its Remove or Restore has the keyboard, and not its name.
    on_button: bool,
}

/// Which way the keyboard goes through controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Down,
    Up,
}

impl PluginManager {
    /// What key `event` does unless a typed confirmation is open: it moves the keyboard, scrolls a
    /// page, or presses the button that has the keyboard. Returns `None` for any other key.
    pub(super) fn focus_key(
        &mut self,
        event: &KeyEvent,
        now: Duration,
        window: ManagerWindow<'_>,
    ) -> Option<ManagerResponse> {
        let shift = event.modifiers == Modifiers::SHIFT;
        if event.state == KeyState::Released || !(shift || event.modifiers == Modifiers::NONE) {
            return None;
        }
        let is = |named| event.key == Key::Named(named);
        if is(NamedKey::Tab) {
            let direction = if shift {
                Direction::Up
            } else {
                Direction::Down
            };
            let order = self.order(window);
            let next = step(&order, self.focus, direction);
            let next = next.or_else(|| step(&order, None, direction));
            return Some(self.focus_on(next, window));
        }
        if is(NamedKey::Enter) || (is(NamedKey::Space) && self.focus.is_some()) {
            if event.state != KeyState::Pressed {
                return None;
            }
            self.space_pressed = is(NamedKey::Space);
            return self.press_focused(now, window);
        }
        if self.stage != ManagerStage::List {
            return None;
        }
        if is(NamedKey::ArrowDown) {
            return Some(self.arrow(Direction::Down, window));
        }
        if is(NamedKey::ArrowUp) {
            return Some(self.arrow(Direction::Up, window));
        }
        if self.page.is_some() || self.confirming.is_some() {
            return None;
        }
        if is(NamedKey::Home) {
            let first = step(&self.names(window), None, Direction::Down);
            return Some(self.focus_on(first, window));
        }
        if is(NamedKey::End) {
            let last = step(&self.names(window), None, Direction::Up);
            return Some(self.focus_on(last, window));
        }
        if is(NamedKey::ArrowRight) && self.focus.is_some_and(is_name) {
            return self.press_focused(now, window);
        }
        None
    }

    /// What the up or down arrow does: it goes to the next plugin's name in the list, or scrolls
    /// the open page.
    fn arrow(&mut self, direction: Direction, window: ManagerWindow<'_>) -> ManagerResponse {
        if self.page.is_some() {
            return self.scroll_page_by_a_line(direction, window);
        }
        let names = self.names(window);
        match step(&names, self.focus.and_then(name_beside), direction) {
            Some(next) => self.focus_on(Some(next), window),
            None => ManagerResponse::default(),
        }
    }

    /// Whether to ignore Enter at `now`, less than a double click after one that did something or
    /// a click that opened a question: a press that soon would answer a question the user hasn't
    /// read. Each one ignored starts the wait again.
    fn ignore_quick_enter(&mut self, now: Duration) -> bool {
        let is_quick = self
            .entered
            .is_some_and(|entered| now.saturating_sub(entered) < DOUBLE_CLICK);
        if is_quick {
            self.entered = Some(now);
        }
        is_quick
    }

    /// Presses the control with the keyboard, as a click on it does, or returns `None` if none on
    /// the screen has it.
    fn press_focused(
        &mut self,
        now: Duration,
        window: ManagerWindow<'_>,
    ) -> Option<ManagerResponse> {
        if self.ignore_quick_enter(now) {
            return Some(ManagerResponse::default());
        }
        let control = self.pressed_by_enter()?;
        let screen = self.draw_hovered(window, Hovered::default());
        if !screen.stops.iter().any(|stop| stop.control == control) {
            return None;
        }
        self.entered = Some(now);
        let in_view = Target::Control(control);
        if !screen.controls.iter().any(|shape| shape.target == in_view) {
            // The user can't see what it would do, so this press only shows it.
            return Some(self.focus_on(Some(control), window));
        }
        let response = self.activate(control);
        // An answer closes the question, so one that is open now is new.
        if self.confirming.is_some() {
            self.start_question(window);
        }
        Some(response)
    }

    /// Gives a question that a key opened the keyboard: its Remove, or its field for the name,
    /// which has it from the start.
    fn start_question(&mut self, window: ManagerWindow<'_>) {
        if self.has_answers() {
            self.focus = Some(CONFIRM);
        }
        let screen = self.draw_hovered(window, Hovered::default());
        if let Some(scroll) = screen.question_scroll {
            self.scroll_to(scroll);
        }
    }

    /// What Enter or Space `event`, the whole of `input`, does in an open typed confirmation: its
    /// field and buttons get it, once they are in view. The text of a Space comes apart from it.
    pub(super) fn press_in_question(
        &mut self,
        event: &KeyEvent,
        input: &Input,
        now: Duration,
        window: ManagerWindow<'_>,
    ) -> ManagerResponse {
        if event.state != KeyState::Pressed || self.ignore_quick_enter(now) {
            return ManagerResponse::default();
        }
        let screen = self.draw_hovered(window, Hovered::default());
        if screen.field.is_some() {
            return self.field_key(input, window);
        }
        self.entered = Some(now);
        self.show(CANCEL, &screen);
        ManagerResponse {
            redraw: true,
            request: None,
        }
    }

    /// What Tab, as `input`, does in an open typed confirmation: the keyboard goes to its next button
    /// or its field, and the question scrolls into view.
    pub(super) fn tab_in_question(
        &mut self,
        input: &Input,
        window: ManagerWindow<'_>,
    ) -> ManagerResponse {
        let response = self.field_key(input, window);
        if response.redraw {
            let screen = self.draw_hovered(window, Hovered::default());
            self.show(CANCEL, &screen);
        }
        response
    }

    /// Closes the toast, and returns the id of the plugin it is about. If its Undo has the keyboard,
    /// the button in the plugin's row gets it.
    pub(super) fn close_toast(&mut self) -> Option<String> {
        let id = self.toast.take()?;
        if self.focus == Some(UNDO) {
            let row = self.index_of(Group::Bundled, &id);
            self.focus = row.map(|index| button_of(Group::Bundled, index));
        }
        Some(id)
    }

    /// Whether a question about a bundled plugin's removal is open that two buttons answer.
    fn has_answers(&self) -> bool {
        let row = self.confirming_row();
        row.is_some_and(|(_, level)| level == ConfirmLevel::Ask)
    }

    /// Closes the question about a bundled plugin's removal, if one is open. If one of its answers
    /// has the keyboard, the button that asked gets it back.
    pub(super) fn close_question(&mut self) {
        let Some(confirming) = self.confirming.take() else {
            return;
        };
        if self.focus.is_some_and(is_answer) {
            self.focus = if self.page.is_some() {
                Some(ACT)
            } else {
                let row = self.index_of(Group::Bundled, &confirming.id);
                row.map(|index| button_of(Group::Bundled, index))
            };
        }
    }

    /// The control Enter presses: the one with the keyboard, or a question's Remove, which is
    /// filled, while neither answer has it.
    fn pressed_by_enter(&self) -> Option<ControlId> {
        self.focus.or(self.has_answers().then_some(CONFIRM))
    }

    /// Gives `control` the keyboard and scrolls it into view.
    fn focus_on(
        &mut self,
        control: Option<ControlId>,
        window: ManagerWindow<'_>,
    ) -> ManagerResponse {
        self.focus = control;
        let screen = self.draw_hovered(window, Hovered::default());
        if let Some(control) = control {
            self.show(control, &screen);
        }
        ManagerResponse {
            redraw: true,
            request: None,
        }
    }

    /// Scrolls to `control` if it is one of `screen`'s in the column.
    fn show(&mut self, control: ControlId, screen: &Screen) {
        let stop = screen.stops.iter().find(|stop| stop.control == control);
        if let Some(scroll) = stop.and_then(|stop| stop.scroll) {
            self.scroll_to(scroll);
        }
    }

    /// Scrolls the open page, or else the list, to `scroll` pixels.
    fn scroll_to(&mut self, scroll: f32) {
        match &mut self.page {
            Some(page) => page.scroll = scroll,
            None => self.scroll = scroll,
        }
    }

    fn scroll_page_by_a_line(
        &mut self,
        direction: Direction,
        window: ManagerWindow<'_>,
    ) -> ManagerResponse {
        let max = self.draw_hovered(window, Hovered::default()).max_scroll;
        let y = match direction {
            Direction::Down => -1.0,
            Direction::Up => 1.0,
        };
        let delta = WheelDelta::Lines { x: 0.0, y };
        let page = self.page.as_mut();
        ManagerResponse {
            redraw: page.is_some_and(|page| scroll_by(&mut page.scroll, delta, max)),
            request: None,
        }
    }

    /// The controls Tab goes through, in order: a question's answers while one is open, or else
    /// every control of the screen.
    fn order(&self, window: ManagerWindow<'_>) -> Vec<ControlId> {
        let screen = self.draw_hovered(window, Hovered::default());
        let has_answers = self.has_answers();
        let stops = screen.stops.iter().map(|stop| stop.control);
        stops
            .filter(|&control| !has_answers || is_answer(control))
            .collect()
    }

    /// The names of the list's plugins, from the top.
    fn names(&self, window: ManagerWindow<'_>) -> Vec<ControlId> {
        let mut order = self.order(window);
        order.retain(|&control| is_name(control));
        order
    }

    /// Gives the name of the open page's plugin the keyboard, for when the page closes.
    pub(super) fn focus_shown_plugin(&mut self) {
        let row = self.shown_row();
        self.focus = row.map(|row| name_of(row.group, row.index));
    }

    /// The open page's plugin, as a row whose name has the keyboard.
    fn shown_row(&self) -> Option<FocusedRow> {
        let page = self.page.as_ref()?;
        Some(FocusedRow {
            group: page.group,
            index: self.index_of(page.group, &page.plugin)?,
            plugin: page.plugin.clone(),
            on_button: false,
        })
    }

    /// The row that has the keyboard, or that gets it once the question or the page over the list
    /// closes.
    pub(super) fn focused_row(&self) -> Option<FocusedRow> {
        let focus = self.list_focus();
        if let Some(page) = &self.page {
            // The page's own controls aren't in the list, whose row is the page's plugin.
            return self.shown_row().filter(|_| page.by_key || focus.is_some());
        }
        let control = focus?;
        let (group, index) = row_with(control)?;
        let plugin = match group {
            Group::Bundled => &self.bundled.get(index)?.id,
            Group::Installed => &self.rows.get(index)?.id,
        };
        Some(FocusedRow {
            group,
            index,
            plugin: plugin.clone(),
            on_button: !is_name(control),
        })
    }

    /// The control with the keyboard, or that gets it back once a question about a removal closes.
    fn list_focus(&self) -> Option<ControlId> {
        match self.stage {
            ManagerStage::List => self.focus,
            ManagerStage::ConfirmRemove { .. } => self.asked_from,
        }
    }

    /// Keeps the keyboard on `row`'s plugin after the lists changed, or gives it to the name of the
    /// plugin that took its place if it is gone. So Enter never acts on another plugin's Remove.
    pub(super) fn keep_focus(&mut self, row: Option<FocusedRow>) {
        let Some(row) = row.filter(|_| self.page.is_none()) else {
            return;
        };
        let control = match self.index_of(row.group, &row.plugin) {
            Some(index) if row.on_button => Some(button_of(row.group, index)),
            Some(index) => Some(name_of(row.group, index)),
            None => {
                let last = match row.group {
                    Group::Bundled => self.bundled.len(),
                    Group::Installed => self.rows.len(),
                }
                .checked_sub(1);
                last.map(|last| name_of(row.group, row.index.min(last)))
            }
        };
        match self.stage {
            ManagerStage::List => self.focus = control,
            ManagerStage::ConfirmRemove { .. } => self.asked_from = control,
        }
    }

    fn index_of(&self, group: Group, plugin: &str) -> Option<usize> {
        match group {
            Group::Bundled => self.bundled.iter().position(|row| row.id == plugin),
            Group::Installed => self.rows.iter().position(|row| row.id == plugin),
        }
    }
}

/// The control next to `from` in `order`, which goes from the top, in `direction`; without a `from`
/// in it, the first one that way.
fn step(order: &[ControlId], from: Option<ControlId>, direction: Direction) -> Option<ControlId> {
    let mut ahead = order.to_vec();
    if direction == Direction::Up {
        ahead.reverse();
    }
    let mut ahead = ahead.into_iter();
    if let Some(from) = from.filter(|from| order.contains(from)) {
        let _passed = ahead.find(|&control| control == from);
    }
    ahead.next()
}

/// The plugin's row that `control`, a name or a button, is in.
fn row_with(control: ControlId) -> Option<(Group, usize)> {
    if let Some(index) = bundled::details_of(control).or_else(|| bundled::row_of(control)) {
        return Some((Group::Bundled, index));
    }
    let ControlId(id) = control;
    let index = usize::try_from(id.checked_sub(FIRST_ROW)? / 2).ok()?;
    Some((Group::Installed, index))
}

/// The name in the row that `control` is in.
fn name_beside(control: ControlId) -> Option<ControlId> {
    row_with(control).map(|(group, index)| name_of(group, index))
}

/// The Remove or Restore in the row that `control` is in, which names the row.
pub(super) fn button_beside(control: ControlId) -> Option<ControlId> {
    row_with(control).map(|(group, index)| button_of(group, index))
}

/// Whether `control` answers a question about a bundled plugin's removal.
fn is_answer(control: ControlId) -> bool {
    control == CANCEL || control == CONFIRM
}

/// Whether `control` is a plugin's name in the list.
pub(super) fn is_name(control: ControlId) -> bool {
    name_beside(control) == Some(control)
}

fn name_of(group: Group, index: usize) -> ControlId {
    match group {
        Group::Bundled => details_control(index),
        Group::Installed => row_ids(index).0,
    }
}

fn button_of(group: Group, index: usize) -> ControlId {
    match group {
        Group::Bundled => bundled::row_control(index),
        Group::Installed => row_ids(index).1,
    }
}

#[cfg(test)]
mod tests;
