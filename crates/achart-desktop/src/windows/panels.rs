//! Panels in windows (ADR 0063): where each sits, which gets the pointer and the keys, and what
//! each draws, its popover and a failed panel's notice.
//!
//! A panel's window is its node's owner in the graph and nothing else records it, so a window
//! reads its panels from the graph's owners each time the windows follow the graph. Where a
//! panel sits is view state outside the graph: a [`Placement`], which a shell gives each window
//! (ADR 0064) and an app without a shell, or a test, sets itself.

use std::collections::BTreeMap;

use achart_abi::panel::{Cursor, Event, TextArea, View, Viewed};
use achart_abi::shell::ShellInput;
use achart_core::{ChartId, NodeId, WindowId};
use achart_draw::input::{
    Button, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction, PointerEvent,
    TextEvent, TouchEvent, TouchPhase,
};
use achart_draw::text::{Measure, Run};
use achart_draw::theme::{ColorToken, FontToken, Layer, LengthToken, Mode, Theme, WeightToken};
use achart_draw::{Command, Dash, Font, Length, Paint, Point, Rect, Stroke, Weight};
use achart_host::StopReason;
use achart_view::{Area, Span};
use winit::dpi::LogicalSize;

use super::empty::EmptyStates;
use super::shell::{
    Arranged, ContextPress, HiddenMarks, PlainState, ShellEffect, ShellKeys, ShellSend, ShellState,
    Target, is_paste, send_to_shell,
};
use super::{ChartWindow, WindowError, WindowKey, Windows, end_divider_drag, holds_nothing};
use crate::host::{PanelFrame, PanelTheme};
use crate::{DesktopError, Host};

mod anchor;

pub use anchor::PanelAnchor;

/// Where a window shows its charts and which of its panels it shows where, in the window's
/// pixels.
///
/// A window's panels are drawn in the order of [`panels`](Self::panels), later ones on top, over
/// the charts, and the focused panel's popover above them all. A panel the window doesn't own,
/// or one with an area that isn't finite or has no width or height, is left out. A panel the
/// window owns that isn't listed is hidden: it keeps its node and state, and gets no input.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    /// Where the chart layout goes, or `None` to fill the window with it.
    pub charts: Option<Rect>,
    /// The panels shown, bottom first.
    pub panels: Vec<PlacedPanel>,
}

/// A panel shown in a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedPanel {
    /// The panel's node, which the window owns.
    pub node: NodeId,
    /// Its area, in the window's pixels.
    pub area: Rect,
    /// The step of the ladder of surfaces it is drawn on: 1 for a panel on the background,
    /// 2 for one on a panel (ADR 0061).
    pub step: u8,
}

/// The charts a window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shown {
    /// Its whole layout.
    Layout,
    /// One chart, in place of the layout.
    Alone(ChartId),
}

/// What [`Windows::input`] and [`Windows::text`] did with an event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Routed {
    /// Whether the windows should draw again.
    pub redraw: bool,
    /// Whether a chart, a panel or the shell used the event. A key nothing used goes on to the
    /// [`Keymap`](crate::Keymap).
    pub used: bool,
}

/// The step a popover is drawn on, above every panel (ADR 0063).
pub(super) const POPOVER_STEP: u8 = Theme::RAISED_STEP;

/// The most text a paste sends, in bytes. Longer text, such as a copied log, could run the panel
/// out of fuel or memory as it inserts it, so the chord goes on as a key instead (ADR 0009).
pub(super) const MAX_PASTE_BYTES: usize = 64 * 1024;

/// A window's panels as it shows them, and who has its pointer and keys.
#[derive(Clone, Debug, Default)]
pub(super) struct PanelState {
    placement: Placement,
    /// The panel keys go to in place of the focused chart, if one has the window's keyboard.
    pub(super) focus: Option<NodeId>,
    /// Which button has focus if the panel with the keyboard fails.
    notice_button: NoticeButton,
    /// Whether another window or app has the keyboard. The focused panel keeps its focus, but
    /// draws and takes text as a panel without it until the window has the keyboard again.
    pub(super) inactive: bool,
    /// The panel under the pointer.
    pub(super) pointer: Option<NodeId>,
    /// What a press captured the pointer for, until the release.
    pub(super) captured: Option<Captor>,
    /// The panel that was sent a press of the primary button and neither its release nor that the
    /// pointer left ([`Windows::end_unheard_press`]).
    pressed: Option<NodeId>,
    /// What each finger touching the window captured, from its start to its end.
    pub(super) touches: BTreeMap<u64, Captor>,
    /// The cursor the pointer shows.
    pub(super) cursor: Cursor,
    /// Where each failed panel's notice put its buttons at the last draw, in its pixels.
    notices: BTreeMap<NodeId, NoticeButtons>,
    /// The Theme the window's panels were last sent, and what it was made from.
    sent: Option<SentTheme>,
    /// Each shown panel's draw list as the window last drew it, with what it was drawn from.
    drawn: BTreeMap<NodeId, Drawn>,
    /// The shell's items and its part of the pointer and the keyboard (ADR 0064).
    pub(super) shell: ShellState,
    /// Host-drawn title-bar marks and dropdown list for hidden privileged panels (ADR 0064).
    pub(super) hidden_marks: HiddenMarks,
    /// Host-drawn plain window bar, active tab and title-bar `Shells` entry (ADR 0064).
    pub(super) plain: PlainState,
    /// The Restore buttons of the charts' empty states (#693).
    pub(super) empty: EmptyStates,
}

/// The Theme a window sends its panels, and the theme and measurer it was made from.
#[derive(Clone, Debug)]
struct SentTheme {
    layers: Vec<Layer>,
    mode: Mode,
    generation: u64,
    theme: PanelTheme,
    /// Moves on each time the Theme changes, so the panels' lists are resolved again.
    version: u64,
}

/// A panel's draw list, resolved for its window, and what it was made from.
#[derive(Clone, Debug)]
struct Drawn {
    key: DrawKey,
    /// The panel's list in a clip to its area.
    panel: Command,
    /// Its popover, in a clip to the window, if it draws one.
    popover: Option<Command>,
}

/// What a panel's resolved list depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DrawKey {
    placed: PlacedPanel,
    /// The version of the panel's last View.
    view: u64,
    error: bool,
    /// The version of the window's Theme.
    theme: u64,
    /// The window's size, which the popover's clip covers.
    size: (u32, u32),
}

impl PanelState {
    /// Forgets every panel that isn't among `panels`, as after an edit that took one away.
    pub(super) fn keep(&mut self, panels: &[NodeId]) {
        let has = |node: &Option<NodeId>| node.is_some_and(|node| panels.contains(&node));
        if !has(&self.focus) {
            self.focus = None;
        }
        self.touches.retain(|_, captor| match captor {
            Captor::Panel(node) => panels.contains(node),
            Captor::Charts | Captor::Shell => true,
        });
        self.drawn.retain(|node, _| panels.contains(node));
        if !has(&self.pointer) {
            self.pointer = None;
            self.cursor = Cursor::Arrow;
        }
        if let Some(Captor::Panel(node)) = self.captured
            && !panels.contains(&node)
        {
            self.captured = None;
        }
        self.notices.retain(|node, _| panels.contains(node));
        self.hidden_marks.keep(panels);
        self.plain.keep(panels);
        if !has(&self.pressed) {
            self.pressed = None;
        }
    }
}

/// What a press captured the pointer for: the charts, so a drag on a chart that crosses a panel
/// stays with the chart, a panel, or the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Captor {
    /// The window's charts.
    Charts,
    /// A panel, by its node.
    Panel(NodeId),
    /// The shell.
    Shell,
}

impl Captor {
    /// What captures the pointer for `target`.
    const fn of(target: Target) -> Self {
        match target {
            Target::Shell => Self::Shell,
            Target::Panel(node) => Self::Panel(node),
            Target::Charts => Self::Charts,
        }
    }
}

impl PanelState {
    /// Whether the panel `node` has the keyboard: it has the window's, and the window has the
    /// system's.
    pub(super) fn has_keyboard(&self, node: NodeId) -> bool {
        self.focus == Some(node) && !self.inactive
    }

    pub(super) fn notice_focus(&self, node: NodeId) -> Option<NoticeButton> {
        self.has_keyboard(node).then_some(self.notice_button)
    }

    /// Whether the window last drew the panel `node` with the mark of a View that failed.
    pub(super) fn drew_error_mark(&self, node: NodeId) -> bool {
        self.drawn.get(&node).is_some_and(|drawn| drawn.key.error)
    }

    /// Whether the shell `running`, as [`Host::running_shell`] gives it, has the window's
    /// keyboard: one that failed, was replaced or is hidden behind the plain window has nothing.
    pub(super) fn shell_keys(&self, running: Option<u64>) -> bool {
        !self.plain.is_active() && self.shell.has_keys() && self.shell.generation == running
    }

    /// Transitions the window into or out of plain-window mode, clearing transient captures and
    /// hover state when the mode changes.
    pub(super) fn follow_plain(&mut self, plain_active: bool) -> bool {
        if !self.plain.follow(plain_active) {
            return false;
        }
        self.captured = None;
        self.touches.clear();
        self.pointer = None;
        self.shell.asked = None;
        self.shell.hovered = None;
        self.shell.pointer = false;
        self.shell.title_bar_press = false;
        self.cursor = Cursor::Arrow;
        self.hidden_marks.clear();
        true
    }

    /// Forgets the shell's items and its part of the pointer and the keyboard, with what it
    /// captured, unless they are of `running`, the shell that runs now as
    /// [`Host::running_shell`] gives it. Returns whether they weren't. The title-bar area is the
    /// app's, and stays.
    pub(super) fn follow_shell(&mut self, running: Option<u64>) -> bool {
        if self.shell.generation == running {
            return false;
        }
        if self.shell.pointer {
            self.cursor = Cursor::Arrow;
        }
        self.shell.forget(running);
        self.hidden_marks.clear();
        self.plain.close_dropdown();
        if self.captured == Some(Captor::Shell) {
            self.captured = None;
        }
        self.touches.retain(|_, captor| *captor != Captor::Shell);
        true
    }
}

impl ChartWindow {
    /// The window's placement of its charts and panels.
    #[must_use]
    pub fn placement(&self) -> &Placement {
        &self.panel_state.placement
    }

    /// The panel that has the window's keyboard, if a panel has it rather than a chart.
    #[must_use]
    pub fn panel_focus(&self) -> Option<NodeId> {
        self.panel_state.focus
    }

    /// Which charts the window shows, or `None` if the shell's items or a plain-window panel tab
    /// hide them. A plain window too small to draw a chart counts as showing its layout.
    pub(super) fn shown(&self) -> Option<Shown> {
        let plain = &self.panel_state.plain;
        if plain.is_active() {
            return plain.tab().panel().is_none().then_some(Shown::Layout);
        }
        let Some(arranged) = self.arranged() else {
            return Some(Shown::Layout);
        };
        let (_, alone) = arranged.charts().filter(|&(rect, _)| has_area(rect))?;
        Some(alone.map_or(Shown::Layout, Shown::Alone))
    }

    /// The charts the window [shows](Self::shown), and the area it gives them in a window of `size`.
    /// `None` too if a plain window has no room for them.
    pub(super) fn charts_shown(&self, size: LogicalSize<u32>) -> Option<(Area, Shown)> {
        let shown = self.shown()?;
        let plain = &self.panel_state.plain;
        let rect = if plain.is_active() {
            let rect = plain.content_rect(size, self.panel_state.shell.title_bar);
            Some(Some(rect).filter(|&rect| has_area(rect))?)
        } else if let Some(arranged) = self.arranged() {
            Some(arranged.charts()?.0)
        } else {
            self.panel_state.placement.charts
        };
        let area = rect.map_or_else(
            || super::window_area(size),
            |rect| Area {
                x: Span::new(f64::from(rect.x), f64::from(rect.x + rect.width)),
                y: Span::new(f64::from(rect.y), f64::from(rect.y + rect.height)),
            },
        );
        Some((area, shown))
    }

    /// Where the shell puts the legend of the chart `chart`, and the width of its header above it.
    /// `None` where the chart puts its own, as in the plain window and without a shell.
    pub(super) fn legend_place(&self, chart: ChartId) -> (Option<Point>, Option<f32>) {
        if self.panel_state.plain.is_active() {
            return (None, None);
        }
        self.arranged()
            .map_or((None, None), |arranged| arranged.legend(chart))
    }

    /// Whether the charts are the topmost thing at `point`, with no region of the shell, panel or
    /// popover over them.
    pub(super) fn is_over_charts(&self, host: &Host, point: Point) -> bool {
        let shown = self.shown_panels();
        let popover = self.popover(host, &shown);
        Pointing::at(self, &shown, popover, point).target == Target::Charts
    }

    /// The panels the window shows, bottom first: the active panel tab in plain-window mode, or
    /// those the shell's items or the placement place that it owns, with an area.
    pub(super) fn shown_panels(&self) -> Vec<PlacedPanel> {
        if self.panel_state.plain.is_active() {
            return self.panel_state.plain.shown_panel(&self.panels);
        }
        let placed = match self.arranged() {
            Some(arranged) => arranged.panels(&self.panels),
            None => self.panel_state.placement.panels.clone(),
        };
        placed
            .into_iter()
            .filter(|placed| self.panels.contains(&placed.node) && has_area(placed.area))
            .collect()
    }

    /// The focused panel's popover, in the window's pixels, if it shows one.
    fn popover(&self, host: &Host, shown: &[PlacedPanel]) -> Option<(NodeId, Rect)> {
        let node = self.panel_state.focus?;
        if !self.panel_state.has_keyboard(node) {
            return None;
        }
        let placed = shown.iter().find(|placed| placed.node == node)?;
        let popover = host.panel_viewed(node)?.popover.as_ref()?;
        Some((node, moved(popover.rect, placed.area)))
    }
}

impl Windows {
    /// Places the window `key`'s charts and panels, until the next call. A focused panel the
    /// new placement hides loses the window's keyboard to the charts, with
    /// [`TextEvent::FocusLost`].
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open.
    pub fn place(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        placement: Placement,
    ) -> Result<(), WindowError> {
        self.sync_shell_state(host, None);
        let window = self
            .open
            .get_mut(&key)
            .ok_or(WindowError::NoSuchWindow(key))?;
        window.panel_state.placement = placement;
        let shown = window.shown_panels();
        window.panel_state.hidden_marks.hide_only(&shown);
        if let Some(focus) = window.panel_state.focus
            && !is_shown(&shown, focus)
        {
            move_focus(host, WindowId(key.0), &mut window.panel_state, None);
            self.sync_shell_state(host, None);
        }
        Ok(())
    }

    /// Records that the window `key` got the keyboard from the system, or lost it, as the event
    /// loop reports. The window's focused panel keeps its focus, but gets
    /// [`TextEvent::FocusLost`] and draws as a panel without focus, with no caret, focus ring or
    /// popover, while the window hasn't the keyboard, and [`TextEvent::FocusGained`] when it
    /// has it again. Returns whether the window should draw again.
    pub fn set_focused(&mut self, host: &mut Host, key: WindowKey, focused: bool) -> bool {
        if focused && self.open.contains_key(&key) {
            self.focused = Some(key);
        } else if self.focused == Some(key) {
            self.focused = None;
        }
        self.sync_shell_state(host, None);
        let was_dragging = self.is_dragging(host, key);
        let Some(window) = self.open.get_mut(&key) else {
            return false;
        };
        let mut ended_drag = false;
        if !focused {
            ended_drag = end_divider_drag(window, key, host.graph_mut());
            for &chart in window.views.keys() {
                ended_drag |= host.cancel_drawing_drag(chart);
            }
            window.panel_state.captured = None;
            window.panel_state.cursor = Cursor::Arrow;
            window.panel_state.plain.close_dropdown();
            if was_dragging {
                // It names the chart the drag began on, and the pointer may be anywhere by now.
                ended_drag |= window.panel_state.shell.hovered.take().is_some();
            }
        }
        let state = &mut window.panel_state;
        if state.inactive != focused {
            return ended_drag;
        }
        state.inactive = !focused;
        let event = if focused {
            TextEvent::FocusGained
        } else {
            TextEvent::FocusLost
        };
        if !state.plain.is_active() && state.shell.has_keys() {
            let _sent = send_to_shell(host, key, Event::Text(event), None);
            self.sync_shell_state(host, None);
            return true;
        }
        let Some(node) = state.focus else {
            return ended_drag;
        };
        let _handled = host.panel_input(node, Event::Text(event));
        true
    }

    /// Opens a panel of the loaded plugin `plugin` with `settings` in the window `key`: the
    /// host adds its node with the window as its owner, in one undo step, so an undo closes it
    /// and a redo opens it again. The window shows it once a [`Placement`] lists it.
    ///
    /// # Errors
    ///
    /// [`DesktopError::NotAPanel`] if the plugin has no panel role, and the errors of
    /// [`Host::add_node`]. [`DesktopError::Settings`] if the graph has no window `key`.
    pub fn open_panel(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        plugin: &str,
        settings: Vec<u8>,
    ) -> Result<NodeId, DesktopError> {
        let node = host.add_panel(plugin, settings, WindowId(key.0))?;
        self.follow_graph(host);
        Ok(node)
    }

    /// Opens a new window holding a panel of the loaded plugin `plugin` with `settings`, and
    /// returns the window's key and the panel's node. The graph gets the window and the panel
    /// in one undo group.
    ///
    /// # Errors
    ///
    /// As [`open_panel`](Self::open_panel). Nothing changes then.
    pub fn open_panel_window(
        &mut self,
        host: &mut Host,
        plugin: &str,
        settings: Vec<u8>,
    ) -> Result<(WindowKey, NodeId), DesktopError> {
        let key = self.free_key(host.graph());
        let graph = host.graph_mut();
        graph.begin_group();
        // `free_key` gives a key the graph has no window for, below the bound.
        let _added = graph.add_window(WindowId(key.0));
        match host.add_panel(plugin, settings, WindowId(key.0)) {
            Ok(node) => {
                host.graph_mut().end_group();
                self.follow_graph(host);
                Ok((key, node))
            }
            Err(error) => {
                // Taking back a window's add builds no node and records no app edit, so it
                // can't fail and leaves nothing for the app to apply.
                let _taken_back = host.with_factory(|graph, factory| graph.abandon_group(factory));
                Err(error)
            }
        }
    }

    /// Closes the panel `node` of the window `key`: the graph removes its node, with its owner,
    /// its settings layers and the nodes it [owns](achart_core::Owner::Node), in one undo group,
    /// so an undo puts them back in this window. If it was all the window held, the window
    /// closes in the same group, and its key is returned.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, and [`WindowError::NoSuchPanel`]
    /// if it has no such panel. Nothing changes then.
    pub fn close_panel(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        node: NodeId,
    ) -> Result<Option<WindowKey>, WindowError> {
        let window = self.open.get(&key).ok_or(WindowError::NoSuchWindow(key))?;
        if !window.panels.contains(&node) {
            return Err(WindowError::NoSuchPanel(node));
        }
        let id = WindowId(key.0);
        let graph = host.graph_mut();
        graph.begin_group();
        let _removed = host.edit_keeping_settings(|graph| graph.remove(node));
        let graph = host.graph_mut();
        if holds_nothing(graph, id) {
            graph.remove_window(id);
        }
        graph.end_group();
        let closed = !graph.has_window(id);
        self.follow_graph(host);
        Ok(closed.then_some(key))
    }

    /// Closes a panel as [`close_panel`](Self::close_panel) does, for the shell or the user, and
    /// tells the app.
    pub(super) fn close_panel_and_report(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        node: NodeId,
    ) -> Result<(), WindowError> {
        // Built before the close, which removes the node that names the plugin.
        let closed = panel_closed_effect(host, key, node);
        self.close_panel(host, key, node)?;
        self.effects.extend(closed);
        Ok(())
    }

    /// Gives the panel `node` of the window `key` the window's keyboard, or gives it back to the
    /// charts with `None`, as a shell moves focus between panels. The panel that had it gets
    /// [`TextEvent::FocusLost`] and the one that gets it [`TextEvent::FocusGained`]. Returns
    /// whether the focus moved, so the window draws again.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, and [`WindowError::NoSuchPanel`]
    /// if `node` isn't one of its panels.
    pub fn focus_panel(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        node: Option<NodeId>,
    ) -> Result<bool, WindowError> {
        self.sync_shell_state(host, None);
        let window = self
            .open
            .get_mut(&key)
            .ok_or(WindowError::NoSuchWindow(key))?;
        if let Some(node) = node
            && !window.panels.contains(&node)
        {
            return Err(WindowError::NoSuchPanel(node));
        }
        let moved = move_focus(host, WindowId(key.0), &mut window.panel_state, node);
        self.sync_shell_state(host, None);
        Ok(moved)
    }

    /// Sends a text event of the input method to the shell or the panel with the window
    /// `key`'s keyboard, in place of the keys it typed (ADR 0009). Nothing uses it if neither
    /// the shell nor a shown panel has the keyboard.
    pub fn text(&mut self, host: &mut Host, key: WindowKey, event: TextEvent) -> Routed {
        self.sync_shell_state(host, None);
        let mut routed = Routed::default();
        let shell_keys = self
            .open
            .get(&key)
            .is_some_and(|window| window.panel_state.shell_keys(host.running_shell()));
        if shell_keys {
            let send = ShellSend {
                event: Event::Text(event),
                chart: None,
                pointing: false,
            };
            self.send_shell(host, key, send, &mut routed);
            self.sync_shell_state(host, None);
            return routed;
        }
        let Some(window) = self.open.get_mut(&key) else {
            return routed;
        };
        if window.panel_state.plain.blocks_panel_text() {
            return Routed {
                redraw: false,
                used: true,
            };
        }
        let shown = window.shown_panels();
        let focused = window.panel_state.focus;
        if let Some(node) = focused.filter(|&node| is_shown(&shown, node))
            && let Some(handled) = host.panel_input(node, Event::Text(event))
        {
            routed.redraw = handled.redraw;
            routed.used = handled.used;
        }
        routed
    }

    /// The cursor the pointer shows over the window `key`: the one the panel under it asked
    /// for, or the arrow.
    #[must_use]
    pub fn cursor(&self, key: WindowKey) -> Cursor {
        self.open
            .get(&key)
            .map_or(Cursor::Arrow, |window| window.panel_state.cursor)
    }

    /// The focused text field and caret of the shell or the panel with the window `key`'s
    /// keyboard, in its pixels, by which the input method places its candidate window
    /// (ADR 0009). `None` if neither has a text field with focus, or the window hasn't the
    /// system's keyboard.
    #[must_use]
    pub fn text_area(&self, host: &Host, key: WindowKey) -> Option<TextArea> {
        let window = self.open.get(&key)?;
        if window.panel_state.shell_keys(host.running_shell()) {
            return self.shell_text_area(key);
        }
        if window.panel_state.plain.blocks_panel_text() {
            return None;
        }
        let node = window.panel_state.focus?;
        if !window.panel_state.has_keyboard(node) {
            return None;
        }
        let shown = window.shown_panels();
        let placed = shown.iter().find(|placed| placed.node == node)?;
        let area = host.panel_viewed(node)?.text_area?;
        Some(TextArea {
            field: moved(area.field, placed.area),
            caret: moved(area.caret, placed.area),
        })
    }

    /// The draw list of the window `key`'s panels, of `size`, to draw after
    /// [`draw`](Self::draw)'s charts: each panel's surface and list, in a clip to its area, a
    /// failed panel's notice in its place, and the focused panel's popover on top, in a clip to
    /// the window. `theme` is the app's theme, under the window's own layer.
    ///
    /// The host sends a panel a Theme before its first View and when a length, duration, font
    /// or weight changes, and asks for a View only when its last list may be stale; otherwise
    /// it draws that list. A View that answers with an error draws the last list with a mark
    /// in its corner. Each list is drawn on its panel's step of the ladder of surfaces, the
    /// popover on step 2, with the colours resolved here, so the window's renderer draws them
    /// as given.
    pub fn draw_panels(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        size: LogicalSize<u32>,
        theme: &Theme,
    ) -> Vec<Command> {
        let (panels, popover) = self.panel_lists(host, key, size, theme);
        let mut commands: Vec<Command> = panels.into_iter().map(|(_, list)| list).collect();
        commands.extend(popover);
        commands
    }

    /// Each shown panel's list in a clip to its area, bottom first, and the focused panel's
    /// popover, as [`draw_panels`](Self::draw_panels) draws them.
    pub(super) fn panel_lists(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        size: LogicalSize<u32>,
        theme: &Theme,
    ) -> (Vec<(NodeId, Command)>, Option<Command>) {
        let Some(window) = self.open.get_mut(&key) else {
            return (Vec::new(), None);
        };
        let theme = window.themed.window.as_ref().unwrap_or(theme);
        let shown = window.shown_panels();
        let state = &mut window.panel_state;
        // A clone, a few dozen values, so the state stays free to change below.
        let _fonts = host.enter_theme(theme);
        let sent = sent_theme(&mut state.sent, theme, host.measure_generation()).clone();
        state.notices.clear();
        let mut lists = Vec::new();
        let mut popover = None;
        for placed in shown {
            let Some((panel, shown)) = draw_panel(state, host, placed, (&sent, theme), size) else {
                continue;
            };
            lists.push((placed.node, panel));
            if shown.is_some() {
                popover = shown;
            }
        }
        (lists, popover)
    }

    /// Tells the panel the primary button went down in that the pointer left it, if `input` says
    /// that the button came up or the pointer left the window and the panel hasn't heard of it.
    /// Returns whether the panel wants to be drawn again.
    ///
    /// Something above the panels can take a release, such as a mark in the title bar or an open
    /// menu. The panel would go on as if the button were down, and take a pointer that only passes
    /// by for a drag. It could even order with it (ADR 0105), so this runs after every input,
    /// whatever took it.
    pub(super) fn end_unheard_press(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        input: &Input,
    ) -> bool {
        let Input::Pointer(event) = input else {
            return false;
        };
        let ends = matches!(
            event.action,
            PointerAction::Released(Button::Primary) | PointerAction::Left
        );
        let window = self.open.get_mut(&key).filter(|_| ends);
        // A panel that was hidden meanwhile gets nothing. It lost the focus then, which ends its
        // presses too.
        let pressed = window.and_then(|window| {
            let node = window.panel_state.pressed.take()?;
            is_shown(&window.shown_panels(), node).then_some(node)
        });
        let Some(node) = pressed else {
            return false;
        };
        let leave = PointerEvent {
            action: PointerAction::Left,
            point: Point::new(0.0, 0.0),
            modifiers: event.modifiers,
        };
        host.panel_input(node, Event::Input(Input::Pointer(leave)))
            .is_some_and(|handled| handled.redraw)
    }

    /// Hands `input` in the window `key`, of `size`, to a panel or the shell if one takes it,
    /// and returns what the charts get.
    ///
    /// A pointer event goes to what a press captured it for, else to the focused panel's
    /// popover if it holds the point, else to the topmost item under it: while the shell
    /// arranges the window, a region of one of its drawings, a panel or the charts, and the
    /// shell for a point none holds; otherwise the topmost panel under it, or the charts. What
    /// it left gets [`PointerAction::Left`], and a press captures the pointer and moves the
    /// keyboard to the panel or the charts it lands on. A secondary-button press on a chart
    /// goes to the shell with the chart, and the window keeps where it was. A primary press on
    /// the title bar where the shell claims no region moves the window. A touch goes to what
    /// its finger's start landed on, and the wheel to what is under it. A key goes to the shell
    /// or the panel with the keyboard, which takes it even when it doesn't use it, so the key
    /// goes on to the keymap rather than to a chart. The platform's paste chord, while the
    /// shell's or the panel's last View reported a text area, sends the clipboard's text as a
    /// commit in place of the key (ADR 0009).
    pub(super) fn route_to_panel(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        input: &Input,
        routed: &mut Routed,
    ) -> ForCharts {
        self.sync_shell_state(host, None);
        let (for_charts, pressed, shell_send) = {
            let Some(window) = self.open.get_mut(&key) else {
                return ForCharts::Nothing;
            };
            let shown = window.shown_panels();
            let popover = window.popover(host, &shown);
            let pointing = match input {
                Input::Pointer(event) => {
                    Some(Pointing::of(window, host, &shown, popover, (event, size)))
                }
                Input::Wheel(event) => Some(Pointing::at(window, &shown, popover, event.point)),
                Input::Touch(event) => Some(Pointing::at(window, &shown, popover, event.point)),
                Input::Key(_) => None,
            };
            let text_field = window.arranged().is_some_and(Arranged::has_text_area);
            let mut routing = Routing {
                host,
                key,
                state: &mut window.panel_state,
                shown: &shown,
                routed,
                shell_send: None,
            };
            let (for_charts, pressed) = match (input, pointing) {
                (Input::Pointer(event), Some(pointing)) => routing.pointer(pointing, event),
                (Input::Wheel(_), Some(pointing)) => {
                    (routing.send_at(pointing.target, input), None)
                }
                (Input::Touch(event), Some(pointing)) => {
                    (routing.touch(pointing.target, event, input), None)
                }
                (Input::Key(_), _) => routing.key(input, text_field),
                (Input::Pointer(_) | Input::Wheel(_) | Input::Touch(_), None) => {
                    (ForCharts::All, None)
                }
            };
            (for_charts, pressed, routing.shell_send)
        };
        if let Some(send) = shell_send {
            self.send_shell(host, key, send, routed);
        }
        if let Some((node, button)) = pressed {
            routed.redraw = true;
            match button {
                NoticeButton::Restart => {
                    // A restart that fails leaves the panel failed, and its notice stays.
                    let _restarted = host.restart(node);
                }
                NoticeButton::Close => {
                    // The window has the panel: its notice was drawn there.
                    let _closed = self.close_panel_and_report(host, key, node);
                }
            }
        }
        self.sync_shell_state(host, None);
        for_charts
    }
}

/// What to tell the app once the panel `node` of `window`, which is still open, has closed.
pub(super) fn panel_closed_effect(
    host: &Host,
    window: WindowKey,
    node: NodeId,
) -> Option<ShellEffect> {
    let plugin = host.graph().description(node)?.kind.clone();
    Some(ShellEffect::PanelClosed {
        window,
        node,
        plugin,
    })
}

/// What the charts get of an event after the panels and the shell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ForCharts {
    /// The event, which nothing else took.
    All,
    /// Nothing: a panel or the shell took the event.
    Nothing,
    /// A panel or the shell took the pointer, so the chart under it last gets this
    /// [`PointerAction::Left`].
    Leave(PointerEvent),
}

/// A notice button a press landed on, and the failed panel it's in.
type NoticePress = Option<(NodeId, NoticeButton)>;

/// Where a pointer, wheel or touch event lands among a window's items, before any capture.
#[derive(Clone, Copy, Debug)]
struct Pointing {
    /// What holds the point.
    target: Target,
    /// Whether the point is on the title bar where the shell claims no region.
    bare_title_bar: bool,
    /// The chart under a secondary-button press and its area, while the shell arranges the
    /// window.
    context: Option<(ContextPress, Area)>,
}

impl Pointing {
    /// Where a pointer event lands in `window`, of `size`, with its `shown` panels and the
    /// focused panel's `popover`.
    fn of(
        window: &ChartWindow,
        host: &Host,
        shown: &[PlacedPanel],
        popover: Option<(NodeId, Rect)>,
        (event, size): (&PointerEvent, LogicalSize<u32>),
    ) -> Self {
        let mut pointing = Self::at(window, shown, popover, event.point);
        let Some(arranged) = window.arranged() else {
            return pointing;
        };
        pointing.bare_title_bar = event.action == PointerAction::Pressed(Button::Primary)
            && pointing.target == Target::Shell
            && arranged.on_bare_title_bar(event.point);
        if event.action == PointerAction::Pressed(Button::Secondary)
            && pointing.target == Target::Charts
            && let Some((chart, area)) = window.chart_at(event.point, size)
        {
            let press = ContextPress {
                chart,
                point: event.point,
                // The pointer moved over the chart before it pressed, so the chart's crosshair
                // is under the press.
                time: window
                    .crosshair_time(host.graph(), chart, area)
                    .ok()
                    .flatten(),
            };
            pointing.context = Some((press, area));
        }
        pointing
    }

    /// What holds `point` in `window`, with its `shown` panels and the focused panel's
    /// `popover`.
    fn at(
        window: &ChartWindow,
        shown: &[PlacedPanel],
        popover: Option<(NodeId, Rect)>,
        point: Point,
    ) -> Self {
        let target = match (popover, window.arranged()) {
            (Some((node, rect)), _) if contains(rect, point) => Target::Panel(node),
            (_, Some(arranged)) => arranged.target(point, shown),
            (_, None) => {
                pointer_target(point, shown, popover, None).map_or(Target::Charts, Target::Panel)
            }
        };
        Self {
            target,
            bare_title_bar: false,
            context: None,
        }
    }
}

/// What routing one event among a window's panels and its shell works with.
struct Routing<'a> {
    host: &'a mut Host,
    /// The window.
    key: WindowKey,
    state: &'a mut PanelState,
    /// The panels the window shows, bottom first.
    shown: &'a [PlacedPanel],
    routed: &'a mut Routed,
    /// Event deferred to send to the shell once `Routing` releases its borrow on `Windows::open`.
    shell_send: Option<ShellSend>,
}

impl Routing<'_> {
    /// Routes a pointer event, as [`route_to_panel`](Windows::route_to_panel) says, landing as
    /// `pointing` says. Returns what the charts get, and the notice button a press landed on,
    /// which the caller acts on.
    fn pointer(&mut self, pointing: Pointing, event: &PointerEvent) -> (ForCharts, NoticePress) {
        let captured = self.capture();
        let target = match (event.action, captured) {
            (PointerAction::Left, _) | (_, Some(Captor::Charts)) => Target::Charts,
            (_, Some(Captor::Panel(node))) => Target::Panel(node),
            (_, Some(Captor::Shell)) => Target::Shell,
            (
                PointerAction::Moved | PointerAction::Pressed(_) | PointerAction::Released(_),
                None,
            ) => pointing.target,
        };
        self.leave(target, event);
        let leave = ForCharts::Leave(PointerEvent {
            action: PointerAction::Left,
            ..*event
        });
        if captured.is_none() && pointing.bare_title_bar {
            self.state.shell.title_bar_press = true;
            return (leave, None);
        }
        if captured.is_none()
            && let Some((context, area)) = pointing.context
        {
            // The release goes to the shell too, which opens its menu on one or the other.
            self.state.shell.context = Some(context);
            self.state.shell.context_area = Some(area);
            self.state.captured = Some(Captor::Shell);
            let event = Event::Input(Input::Pointer(*event));
            self.send_shell(event, Some(context.chart));
            return (ForCharts::Nothing, None);
        }
        self.press_and_capture(target, event, captured);
        let node = match target {
            Target::Charts => {
                self.state.cursor = Cursor::Arrow;
                return (ForCharts::All, None);
            }
            Target::Shell => {
                self.send_shell(Event::Input(Input::Pointer(*event)), None);
                return (leave, None);
            }
            Target::Panel(node) => node,
        };
        let Some(placed) = self.placed(node) else {
            return (leave, None);
        };
        let point = local(event.point, placed.area);
        if self.host.panel_failed(node) {
            return (leave, self.notice_press(node, point, event.action));
        }
        match event.action {
            PointerAction::Pressed(Button::Primary) => self.state.pressed = Some(node),
            PointerAction::Released(Button::Primary) => self.state.pressed = None,
            PointerAction::Pressed(_)
            | PointerAction::Released(_)
            | PointerAction::Moved
            | PointerAction::Left => {}
        }
        let moved = Input::Pointer(PointerEvent { point, ..*event });
        self.send(node, Event::Input(moved), true);
        (leave, None)
    }

    /// Routes a key: to the shell or the panel with the keyboard, which takes it, and to the
    /// charts otherwise. The paste chord while the shell has a focused `text_field`, or the
    /// panel's last View reported a text area, pastes instead.
    fn key(&mut self, input: &Input, text_field: bool) -> (ForCharts, NoticePress) {
        let paste = is_paste(input);
        if !self.state.plain.is_active() && self.state.shell.has_keys() {
            let pasted = (paste && text_field).then(|| self.pasted()).flatten();
            self.send_shell(pasted.unwrap_or_else(|| Event::Input(input.clone())), None);
            return (ForCharts::Nothing, None);
        }
        let target = self.state.focus.filter(|&node| is_shown(self.shown, node));
        let Some(node) = target else {
            return (ForCharts::All, None);
        };
        if self.host.panel_failed(node) {
            return (ForCharts::Nothing, self.notice_key(node, input));
        }
        let paste_in_field = paste
            && self
                .host
                .panel_viewed(node)
                .is_some_and(|viewed| viewed.text_area.is_some());
        let pasted = paste_in_field.then(|| self.pasted()).flatten();
        self.send(
            node,
            pasted.unwrap_or_else(|| Event::Input(input.clone())),
            false,
        );
        (ForCharts::Nothing, None)
    }

    fn notice_key(&mut self, node: NodeId, input: &Input) -> NoticePress {
        let focused = self.state.notice_focus(node)?;
        let Input::Key(KeyEvent {
            key: Key::Named(key),
            state: KeyState::Pressed,
            modifiers,
            ..
        }) = input
        else {
            return None;
        };
        if *key == NamedKey::Tab && matches!(*modifiers, Modifiers::NONE | Modifiers::SHIFT) {
            // With two buttons, either direction goes to the other one.
            self.state.notice_button = match focused {
                NoticeButton::Restart => NoticeButton::Close,
                NoticeButton::Close => NoticeButton::Restart,
            };
            self.routed.used = true;
            self.routed.redraw = true;
        } else if matches!(key, NamedKey::Enter | NamedKey::Space) && *modifiers == Modifiers::NONE
        {
            self.routed.used = true;
            return Some((node, focused));
        }
        None
    }

    /// The clipboard's text as a commit, which the field inserts as if typed, or `None` if the
    /// clipboard holds no text or more than [`MAX_PASTE_BYTES`]. No permission guards a paste:
    /// the user pressed the chord, and the plugin gets only what typing would give it
    /// (ADR 0009).
    fn pasted(&self) -> Option<Event> {
        let text = self
            .host
            .clipboard_text()
            .filter(|text| !text.is_empty() && text.len() <= MAX_PASTE_BYTES)?;
        Some(Event::Text(TextEvent::Commit(text)))
    }

    /// What a press captured the pointer for, unless it was a panel no longer shown, whose
    /// capture ends so it swallows nothing.
    fn capture(&self) -> Option<Captor> {
        match self.state.captured {
            Some(Captor::Panel(node)) if !is_shown(self.shown, node) => None,
            captured @ (None | Some(Captor::Charts | Captor::Panel(_) | Captor::Shell)) => captured,
        }
    }

    /// Sends [`PointerAction::Left`] to the panel or the shell the pointer was over, if the
    /// pointer event `event` goes to `target` instead, and notes that `target` is under the
    /// pointer.
    fn leave(&mut self, target: Target, event: &PointerEvent) {
        let now = match target {
            Target::Panel(node) => Some(node),
            Target::Shell | Target::Charts => None,
        };
        if let Some(left) = self.state.pointer.filter(|&node| Some(node) != now)
            && let Some(placed) = self.placed(left)
        {
            let leave = PointerEvent {
                action: PointerAction::Left,
                point: local(event.point, placed.area),
                ..*event
            };
            if let Some(handled) = self
                .host
                .panel_input(left, Event::Input(Input::Pointer(leave)))
            {
                self.routed.redraw |= handled.redraw;
            }
        }
        self.state.pointer = now;
        let over_shell = target == Target::Shell;
        if self.state.shell.pointer && !over_shell {
            let leave = PointerEvent {
                action: PointerAction::Left,
                ..*event
            };
            if let Some((routed, _)) = send_to_shell(
                self.host,
                self.key,
                Event::Input(Input::Pointer(leave)),
                None,
            ) {
                self.routed.redraw |= routed.redraw;
            }
        }
        self.state.shell.pointer = over_shell;
    }

    /// Moves the keyboard to the panel or the charts `target` on a press, and captures the
    /// pointer for `target` until the release. A press on the shell leaves the keyboard where
    /// it is: the shell takes it with its Keyboard target call.
    fn press_and_capture(
        &mut self,
        target: Target,
        event: &PointerEvent,
        captured: Option<Captor>,
    ) {
        if matches!(event.action, PointerAction::Pressed(_)) {
            self.focus(target);
        }
        self.state.captured = match event.action {
            PointerAction::Pressed(_) => Some(Captor::of(target)),
            PointerAction::Released(_) | PointerAction::Left => None,
            PointerAction::Moved => captured,
        };
    }

    /// Moves the keyboard to the panel or the charts `target` after a press or a touch lands
    /// on it.
    fn focus(&mut self, target: Target) {
        let window = WindowId(self.key.0);
        self.routed.redraw |= match target {
            Target::Panel(node) => move_focus(self.host, window, self.state, Some(node)),
            Target::Charts => move_focus(self.host, window, self.state, None),
            Target::Shell => false,
        };
    }

    /// The notice button of the failed panel `node` under `point`, in its pixels, if `action`
    /// pressed it. Over a button the cursor is a hand.
    fn notice_press(&mut self, node: NodeId, point: Point, action: PointerAction) -> NoticePress {
        let button = self
            .state
            .notices
            .get(&node)
            .and_then(|buttons| buttons.hit(point));
        self.state.cursor = button.map_or(Cursor::Arrow, |_| Cursor::Hand);
        let pressed = matches!(action, PointerAction::Pressed(_));
        let button = button.filter(|_| pressed)?;
        self.state.notice_button = button;
        Some((node, button))
    }

    /// Routes a touch `input`, whose event is `event`, landing on `landed`: a finger that
    /// starts captures what it lands on and moves the keyboard to a panel or the charts there,
    /// and its later events go there too, until it ends.
    fn touch(&mut self, landed: Target, event: &TouchEvent, input: &Input) -> ForCharts {
        let captor = match self.state.touches.get(&event.finger) {
            Some(&captor) => Some(captor),
            None if event.phase == TouchPhase::Started => {
                self.focus(landed);
                let captor = Captor::of(landed);
                self.state.touches.insert(event.finger, captor);
                Some(captor)
            }
            None => None,
        };
        if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            self.state.touches.remove(&event.finger);
        }
        match captor {
            Some(Captor::Panel(node)) => {
                // A panel hidden since the finger landed takes the rest of it, and does nothing.
                self.send_at(Target::Panel(node), input);
                ForCharts::Nothing
            }
            Some(Captor::Shell) => {
                self.send_shell(Event::Input(input.clone()), None);
                ForCharts::Nothing
            }
            Some(Captor::Charts) | None => ForCharts::All,
        }
    }

    /// Sends a wheel or touch `input` to `target`, a panel in its pixels or the shell in the
    /// window's, and returns what the charts get: nothing if a panel or the shell took it. A
    /// failed panel takes it and does nothing.
    fn send_at(&mut self, target: Target, input: &Input) -> ForCharts {
        let node = match target {
            Target::Charts => return ForCharts::All,
            Target::Shell => {
                self.send_shell(Event::Input(input.clone()), None);
                return ForCharts::Nothing;
            }
            Target::Panel(node) => node,
        };
        let Some(placed) = self.placed(node) else {
            return ForCharts::All;
        };
        let mut moved = input.clone();
        match &mut moved {
            Input::Wheel(event) => event.point = local(event.point, placed.area),
            Input::Touch(event) => event.point = local(event.point, placed.area),
            Input::Pointer(_) | Input::Key(_) => {}
        }
        self.send(placed.node, Event::Input(moved), true);
        ForCharts::Nothing
    }

    /// Schedules `event` to be sent to the shell once `Routing` drops its borrow on `Windows`,
    /// with the chart a secondary-button press landed on.
    fn send_shell(&mut self, event: Event, chart: Option<ChartId>) {
        let pointing = matches!(event, Event::Input(Input::Pointer(_)));
        self.shell_send = Some(ShellSend {
            event,
            chart,
            pointing,
        });
    }

    /// Sends `event` to the panel `node` and notes its answer, and the cursor it asks for if
    /// `pointing`.
    fn send(&mut self, node: NodeId, event: Event, pointing: bool) {
        if let Some(handled) = self.host.panel_input(node, event) {
            self.routed.redraw |= handled.redraw;
            self.routed.used |= handled.used;
            if pointing {
                self.state.cursor = handled.cursor;
            }
        }
    }

    /// The shown panel `node`.
    fn placed(&self, node: NodeId) -> Option<PlacedPanel> {
        self.shown
            .iter()
            .find(|placed| placed.node == node)
            .copied()
    }
}

/// What the panel `placed` draws in a window of `size` with `state`: its list in a clip to its
/// area, and its popover if it has the keyboard and shows one. A panel whose list and theme
/// haven't changed draws the list the window resolved last time. `None` if the panel's node
/// isn't a panel.
fn draw_panel(
    state: &mut PanelState,
    host: &mut Host,
    placed: PlacedPanel,
    (sent, theme): (&SentTheme, &Theme),
    size: LogicalSize<u32>,
) -> Option<(Command, Option<Command>)> {
    let focused = state.has_keyboard(placed.node);
    let view = View {
        width: placed.area.width,
        height: placed.area.height,
        step: placed.step,
        focused,
    };
    match host.panel_frame(placed.node, &sent.theme, view)? {
        PanelFrame::Drawn {
            viewed,
            error,
            version,
        } => {
            let key = DrawKey {
                placed,
                view: version,
                error,
                theme: sent.version,
                size: (size.width, size.height),
            };
            let kept = state.drawn.get(&placed.node);
            if kept.is_none_or(|kept| kept.key != key) {
                state.drawn.insert(placed.node, drawn(key, viewed, theme));
            }
            let kept = state.drawn.get(&placed.node)?;
            let popover = kept.popover.clone().filter(|_| focused);
            Some((kept.panel.clone(), popover))
        }
        PanelFrame::Failed { plugin, why } => {
            let plugin = plugin.to_owned();
            let focus = state.notice_focus(placed.node);
            let width = placed.area.width;
            let (list, buttons) = notice((&plugin, why), width, theme, host.measurer(), focus);
            state.notices.insert(placed.node, buttons);
            state.drawn.remove(&placed.node);
            let list = panel_list(placed.area, &list, false, theme);
            Some((on_step(placed, list, theme), None))
        }
    }
}

/// The Theme a window with `theme` sends its panels, with the measurer at `generation`, made
/// again only when the theme's layers or mode or the generation changed.
fn sent_theme<'a>(
    sent: &'a mut Option<SentTheme>,
    theme: &Theme,
    generation: u64,
) -> &'a SentTheme {
    let version = sent.as_ref().map_or(0, |sent| sent.version.wrapping_add(1));
    let current = sent.take().filter(|sent| {
        sent.mode == theme.mode() && sent.generation == generation && sent.layers == theme.layers()
    });
    sent.insert(current.unwrap_or_else(|| SentTheme {
        layers: theme.layers().to_vec(),
        mode: theme.mode(),
        generation,
        theme: PanelTheme::of(theme, generation),
        version,
    }))
}

/// The resolved lists of a panel drawn as `key` says, from its last answer `viewed`.
fn drawn(key: DrawKey, viewed: &Viewed, theme: &Theme) -> Drawn {
    let area = key.placed.area;
    let list = panel_list(area, &viewed.commands, key.error, theme);
    let popover = viewed.popover.as_ref().map(|popover| {
        let mut list = popover.commands.clone();
        theme.resolve_tokens(&mut list, POPOVER_STEP);
        over_window(area, key.size, list)
    });
    Drawn {
        key,
        panel: on_step(key.placed, list, theme),
        popover,
    }
}

/// Gives the panel `to` the window `window`'s keyboard, or the charts with `None`, and tells
/// the panel or the shell that loses it and the panel that gets it. Returns whether the focus
/// moved.
pub(super) fn move_focus(
    host: &mut Host,
    window: WindowId,
    state: &mut PanelState,
    to: Option<NodeId>,
) -> bool {
    let from_shell = state.shell.has_keys();
    state.shell.keys = ShellKeys::None;
    state.shell.asked = None;
    if from_shell {
        let _handled = host.shell_input(ShellInput {
            window,
            event: Event::Text(TextEvent::FocusLost),
            chart: None,
        });
    }
    if state.focus == to {
        return from_shell;
    }
    if let Some(lost) = state.focus {
        host.end_panel_presses(lost);
        let _handled = host.panel_input(lost, Event::Text(TextEvent::FocusLost));
    }
    state.focus = to;
    state.notice_button = NoticeButton::Restart;
    if let Some(gained) = to {
        let _handled = host.panel_input(gained, Event::Text(TextEvent::FocusGained));
    }
    true
}

/// The panel a pointer event at `point` goes to, or `None` for the charts: the panel that
/// `captured` the pointer, else the focused panel whose `popover` holds the point, else the
/// topmost of `shown` under it.
pub(super) fn pointer_target(
    point: Point,
    shown: &[PlacedPanel],
    popover: Option<(NodeId, Rect)>,
    captured: Option<NodeId>,
) -> Option<NodeId> {
    if captured.is_some() {
        return captured;
    }
    if let Some((node, rect)) = popover
        && contains(rect, point)
    {
        return Some(node);
    }
    shown
        .iter()
        .rev()
        .find(|placed| contains(placed.area, point))
        .map(|placed| placed.node)
}

/// Whether `node` is among `shown`.
fn is_shown(shown: &[PlacedPanel], node: NodeId) -> bool {
    shown.iter().any(|placed| placed.node == node)
}

/// Whether `rect` holds `point`: its left and top edges do, its right and bottom ones don't,
/// so two areas side by side never both hold a point.
pub(super) fn contains(rect: Rect, point: Point) -> bool {
    point.x >= rect.x
        && point.x < rect.x + rect.width
        && point.y >= rect.y
        && point.y < rect.y + rect.height
}

/// Whether `rect` is finite and has a width and a height.
pub(super) fn has_area(rect: Rect) -> bool {
    [rect.x, rect.y, rect.width, rect.height]
        .into_iter()
        .all(f32::is_finite)
        && rect.width > 0.0
        && rect.height > 0.0
}

/// `point` in the pixels of a panel at `area`.
fn local(point: Point, area: Rect) -> Point {
    Point::new(point.x - area.x, point.y - area.y)
}

/// `rect`, in the pixels of a panel at `area`, in the window's pixels.
fn moved(rect: Rect, area: Rect) -> Rect {
    Rect {
        x: rect.x + area.x,
        y: rect.y + area.y,
        ..rect
    }
}

/// What a panel at `area` draws in its pixels: its surface, then `commands`, then the mark of
/// an `error` answer to its latest View.
pub(super) fn panel_list(
    area: Rect,
    commands: &[Command],
    error: bool,
    theme: &Theme,
) -> Vec<Command> {
    let mut list = Vec::with_capacity(commands.len().saturating_add(2));
    list.push(surface(area));
    list.extend(commands.iter().cloned());
    if error {
        list.push(error_mark(area.width, theme));
    }
    list
}

/// `list`, in the pixels of the panel `placed`, drawn at its area, clipped to it, and in
/// `theme`'s colours on its step of the ladder of surfaces.
pub(super) fn on_step(placed: PlacedPanel, mut list: Vec<Command>, theme: &Theme) -> Command {
    theme.resolve_tokens(&mut list, placed.step);
    in_area(placed.area, list)
}

/// `list`, in the pixels of a panel at `area`, drawn there and clipped to it.
pub(super) fn in_area(area: Rect, list: Vec<Command>) -> Command {
    Command::Clip {
        offset: Point::new(area.x, area.y),
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: area.width,
            height: area.height,
        },
        commands: list,
    }
}

/// `list`, a popover in the pixels of a panel at `area`, drawn there and clipped to the whole
/// window of `size`, so it can reach past the panel.
pub(super) fn over_window(area: Rect, (width, height): (u32, u32), list: Vec<Command>) -> Command {
    Command::Clip {
        offset: Point::new(area.x, area.y),
        // The whole window, in the panel's pixels.
        rect: Rect {
            x: -area.x,
            y: -area.y,
            width: pixels(width),
            height: pixels(height),
        },
        commands: list,
    }
}

/// The panel's surface over its whole `area`, in its pixels, on the step it's drawn on.
fn surface(area: Rect) -> Command {
    Command::FillRects {
        color: Paint::Surface(0),
        rects: vec![Rect {
            x: 0.0,
            y: 0.0,
            width: area.width,
            height: area.height,
        }],
    }
}

/// The mark in the top right corner of a panel `width` pixels wide whose latest View answered
/// with an error.
fn error_mark(width: f32, theme: &Theme) -> Command {
    let side = theme.length(LengthToken::SmallSpace);
    Command::FillRects {
        color: ColorToken::Danger.into(),
        rects: vec![Rect {
            x: width - 2.0 * side,
            y: side,
            width: side,
            height: side,
        }],
    }
}

/// `count` pixels as an `f32`.
#[expect(
    clippy::cast_precision_loss,
    reason = "a window is far narrower than 2^24 pixels, which an f32 counts exactly"
)]
pub(super) fn pixels(count: u32) -> f32 {
    count as f32
}

/// A button of a failed panel's notice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum NoticeButton {
    /// Starts the panel's node again with `Graph::restart`.
    #[default]
    Restart,
    /// Closes the panel.
    Close,
}

/// Where a failed panel's notice put its buttons, in the panel's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct NoticeButtons {
    restart: Rect,
    close: Rect,
}

impl NoticeButtons {
    /// The button under `point`, if one is.
    pub(super) fn hit(&self, point: Point) -> Option<NoticeButton> {
        if contains(self.restart, point) {
            Some(NoticeButton::Restart)
        } else if contains(self.close, point) {
            Some(NoticeButton::Close)
        } else {
            None
        }
    }
}

/// The notice a failed panel shows in its area of `width`, in its pixels: the plugin's id and why
/// it stopped, on two lines if one is too narrow, and a restart and a close button below, laid
/// out with `theme`'s lengths and text measured with `measure`. Returns what draws it and where
/// the buttons are.
pub(super) fn notice(
    failure: (&str, StopReason),
    width: f32,
    theme: &Theme,
    measure: &dyn Measure,
    focus: Option<NoticeButton>,
) -> (Vec<Command>, NoticeButtons) {
    let gap = theme.length(LengthToken::MediumSpace);
    let padding = theme.length(LengthToken::SmallSpace);
    let size = theme.length(LengthToken::TextMd);
    let (mut commands, bottom) = notice_title(failure, width - 2.0 * gap, theme, measure);
    let top = bottom + gap;
    let mut x = gap;
    let mut button = |label: &str, fill: Paint, ink: Paint| {
        let metrics = measure.measure(&run(label, size));
        let rect = Rect {
            x,
            y: top,
            width: metrics.advance + 2.0 * padding,
            height: metrics.height() + 2.0 * padding,
        };
        x += rect.width + gap;
        commands.push(Command::FillRects {
            color: fill,
            rects: vec![rect],
        });
        let origin = Point::new(rect.x + padding, rect.y + padding + metrics.ascent);
        commands.push(text(label, origin, size, ink));
        rect
    };
    let restart = button(
        "Restart",
        ColorToken::Accent.into(),
        ColorToken::OnAccent.into(),
    );
    let close = button("Close", Paint::Surface(1), ColorToken::Text.into());
    if let Some(button) = focus {
        let rect = match button {
            NoticeButton::Restart => restart,
            NoticeButton::Close => close,
        };
        let width = theme.length(LengthToken::FocusWidth);
        commands.push(Command::StrokeRects {
            stroke: Stroke {
                color: ColorToken::Focus.into(),
                width: Length::Token(LengthToken::FocusWidth),
                dash: Dash::SOLID,
            },
            rects: vec![Rect {
                x: rect.x - width,
                y: rect.y - width,
                width: rect.width + 2.0 * width,
                height: rect.height + 2.0 * width,
            }],
        });
    }
    (commands, NoticeButtons { restart, close })
}

/// The text of a failed panel's notice, which names its plugin and says why it stopped, on two
/// lines if one is wider than `width`. Returns it with where it ends.
fn notice_title(
    (plugin, why): (&str, StopReason),
    width: f32,
    theme: &Theme,
    measure: &dyn Measure,
) -> (Vec<Command>, f32) {
    let gap = theme.length(LengthToken::MediumSpace);
    let size = theme.length(LengthToken::TextMd);
    let title = format!("{plugin} {why}");
    let lines = if measure.measure(&run(&title, size)).advance <= width {
        vec![title]
    } else {
        vec![plugin.to_owned(), why.to_string()]
    };
    let mut commands = Vec::new();
    let mut top = gap;
    for line in &lines {
        let metrics = measure.measure(&run(line, size));
        let origin = Point::new(gap, top + metrics.ascent);
        commands.push(text(line, origin, size, ColorToken::Text.into()));
        top += metrics.height();
    }
    (commands, top)
}

/// A run of interface text.
fn run(content: &str, size: f32) -> Run<'_> {
    Run {
        content,
        size,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    }
}

/// Interface text with its baseline's start at `origin`.
fn text(content: &str, origin: Point, size: f32, color: Paint) -> Command {
    Command::Text {
        origin,
        content: content.into(),
        size: Length::Pixels(size),
        color,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(WeightToken::Text),
    }
}

#[cfg(test)]
mod clipboard_tests;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod press_tests;
#[cfg(test)]
mod tests;
