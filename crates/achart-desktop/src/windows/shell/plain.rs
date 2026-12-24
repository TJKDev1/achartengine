//! The plain window's host bar, tab switching, dropdown menu and title-bar `Shells` entry
//! (ADR 0064).
//!
//! When the app's shell fails, when the user picks `"None"`, or when the user opens the escape
//! hatch (`Ctrl+Shift+F12`, the title-bar `Shells` entry, or [`Windows::open_shells_menu`]),
//! every window draws as the plain window: a top bar built with `achart-ui` on surface step 1,
//! and below it either the window's chart layout or the selected panel tab filling the content
//! area.

use std::borrow::Cow;

use achart_abi::panel::{Cursor, Event};
use achart_core::{NodeId, WindowId};
use achart_draw::input::{
    Button as PointerButton, Input, Key, KeyEvent, KeyState, Modifiers, NamedKey, PointerAction,
    PointerEvent, TouchEvent, TouchPhase,
};
use achart_draw::text::{Measure, Metrics, Run};
use achart_draw::theme::{ColorToken, FontToken, LengthToken, Lengths, Theme, WeightToken};
use achart_draw::{Command, Dash, Font, Length, Paint, Point, Rect, Stroke, Weight};
use achart_host::StopReason;
use achart_ui::{
    Area as UiArea, Button, ButtonKind, Frame as UiFrame, Key as UiKey, TextStyle, Ui, Widget,
};
use winit::dpi::LogicalSize;

use super::{ShellEffect, ShellRedraw, send_to_shell};
use crate::Host;
use crate::host::PlainBarMode;
use crate::shell::ShellChoice;
use crate::windows::panels::{contains, has_area, move_focus, pixels};
use crate::windows::{
    ChartWindow, PlacedPanel, Routed, WindowKey, Windows, clear_hovered_chart, end_divider_drag,
};

/// The surface step the plain window's host bar draws on (ADR 0064).
const BAR_STEP: u8 = 1;
/// The surface step dropdown popovers and the title-bar `Shells` button draw on (ADR 0063).
const POPOVER_STEP: u8 = Theme::RAISED_STEP;

const TABS_KEY: UiKey = UiKey::named("plain.tabs");
const RESTART_KEY: UiKey = UiKey::named("plain.restart");
const RESET_KEY: UiKey = UiKey::named("plain.reset");
const RETURN_KEY: UiKey = UiKey::named("plain.return");
const SHELLS_KEY: UiKey = UiKey::named("plain.shells");
const PLUGINS_KEY: UiKey = UiKey::named("plain.plugins");

/// The label of the host bar's button that opens the plugin manager, which every mode of the
/// bar shows so a user who removed their shell can still reach it (#693).
const PLUGINS_LABEL: &str = "Plugins";

const TITLE_BAR_SHELLS_LABEL: &str = "Shells";
const ELLIPSIS: &str = "...";
const ZERO_RECT: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 0.0,
    height: 0.0,
};

/// Result of routing an input event through the plain window bar or title-bar `Shells` entry.
pub(crate) enum PlainInputOutcome {
    /// The bar, dropdown or title-bar `Shells` entry consumed the event; do not route further.
    Handled(Routed),
    /// Event continues on to panels/charts; `redraw` notes whether bar hover cleared.
    PassThrough { redraw: bool },
}

/// Which tab a window shows below the plain window's host bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PlainTab {
    /// The window's chart layout, with dividers and chart input.
    #[default]
    Charts,
    /// One of the window's panels, filling the content area below the bar.
    Panel(NodeId),
}

impl PlainTab {
    pub(crate) const fn panel(self) -> Option<NodeId> {
        match self {
            Self::Charts => None,
            Self::Panel(node) => Some(node),
        }
    }
}

/// Bar geometry and resolved theme metrics computed once per plain-window frame.
pub(crate) struct PreparedPlainBar {
    geom: BarGeometry,
    lengths: Lengths,
    metrics: BarMetrics,
    size: LogicalSize<u32>,
}

/// Per-window state for the plain window's host bar and the title-bar `Shells` entry.
#[derive(Clone, Debug)]
pub(crate) struct PlainState {
    /// Whether this window is currently drawing as the plain window with the host bar.
    active: bool,
    /// Which tab fills the content area below the bar.
    tab: PlainTab,
    /// The `achart-ui` state for the bar's widgets.
    ui: Ui,
    /// The latest `UiArea` laid out on `ui`, cleared when `ui` resets so input never uses `0x0`.
    laid_area: Option<UiArea>,
    /// Lengths from the latest draw, reused by `input` between frames.
    lengths: Option<Lengths>,
    /// The host bar's rectangle in window pixels.
    bar: Rect,
    /// Origin of the `achart-ui` widget tree inside `bar`, in window pixels.
    origin: Point,
    /// Content area below the host bar, in window pixels.
    content: Rect,
    /// State of any open bar dropdown popover (`Shells` or overflowing `Window tabs`).
    dropdown: Dropdown,
    /// Whether the pointer was over the host bar on the previous move.
    pointer_in_bar: bool,
    /// Whether a mouse press started inside the host bar (or closed a dropdown) until release.
    captured: bool,
    /// Touch finger currently captured by the host bar, if any.
    touch: Option<u64>,
    /// Host-drawn title-bar `Shells` button rect while a shell runs with `title_bar: Some(_)`.
    title_bar_shells: Option<Rect>,
}

impl Default for PlainState {
    fn default() -> Self {
        Self {
            active: false,
            tab: PlainTab::default(),
            ui: Ui::default(),
            laid_area: None,
            lengths: None,
            bar: ZERO_RECT,
            origin: Point::new(0.0, 0.0),
            content: ZERO_RECT,
            dropdown: Dropdown::Closed,
            pointer_in_bar: false,
            captured: false,
            touch: None,
            title_bar_shells: None,
        }
    }
}

impl PlainState {
    /// Whether the plain window's host bar is active on this window.
    pub(crate) const fn is_active(&self) -> bool {
        self.active
    }

    /// Which tab is active in plain-window mode.
    pub(crate) const fn tab(&self) -> PlainTab {
        self.tab
    }

    /// Content area below the host bar, computing a default if no draw has run yet.
    pub(crate) fn content_rect(&self, size: LogicalSize<u32>, title_bar: Option<Rect>) -> Rect {
        if has_area(self.content) {
            return self.content;
        }
        let lengths = self.lengths.clone().unwrap_or_else(Lengths::base);
        let metrics = BarMetrics::of(&lengths, lengths.length(LengthToken::TextMd));
        bar_geometry(size, title_bar, metrics, 1).content
    }

    /// The active panel tab placed across the content area on surface step 1, if any.
    pub(crate) fn shown_panel(&self, owned: &[NodeId]) -> Vec<PlacedPanel> {
        let Some(node) = self.tab.panel() else {
            return Vec::new();
        };
        if !owned.contains(&node) || !has_area(self.content) {
            return Vec::new();
        }
        vec![PlacedPanel {
            node,
            area: self.content,
            step: BAR_STEP,
        }]
    }

    /// Falls back to `Charts` when the active panel tab leaves `panels`.
    pub(crate) fn keep(&mut self, panels: &[NodeId]) {
        if let PlainTab::Panel(node) = self.tab
            && !panels.contains(&node)
        {
            self.tab = PlainTab::Charts;
        }
    }

    /// Requests opening the `Shells` dropdown menu on the next draw or input.
    pub(crate) fn request_open_dropdown(&mut self) {
        self.dropdown = Dropdown::WantOpen;
    }

    /// Closes any open bar dropdown and clears transient bar captures.
    pub(crate) fn close_dropdown(&mut self) {
        self.ui = Ui::default();
        self.laid_area = None;
        self.dropdown = Dropdown::Closed;
        self.captured = false;
        self.touch = None;
        self.pointer_in_bar = false;
    }

    /// Transitions `active` to `plain_active`, clearing transient interaction state on changes.
    pub(crate) fn follow(&mut self, plain_active: bool) -> bool {
        if self.active == plain_active {
            return false;
        }
        self.active = plain_active;
        if plain_active {
            self.title_bar_shells = None;
        } else {
            self.close_dropdown();
        }
        true
    }

    /// Whether any bar dropdown (`Shells` or overflowing `Window tabs`) is open or queued.
    pub(crate) const fn dropdown_open(&self) -> bool {
        !matches!(self.dropdown, Dropdown::Closed)
    }

    /// Whether the `Shells` dropdown menu specifically is open or queued to open.
    pub(crate) const fn shells_menu_open(&self) -> bool {
        matches!(
            self.dropdown,
            Dropdown::WantOpen | Dropdown::Open { shells: true, .. }
        )
    }

    /// Whether the open popover currently shown belongs to the `Shells` dropdown.
    const fn is_shells_popover(&self) -> bool {
        matches!(self.dropdown, Dropdown::Open { shells: true, .. })
    }

    /// Whether the host bar currently blocks IME/text input from reaching an active panel tab.
    pub(crate) fn blocks_panel_text(&self) -> bool {
        self.active && (self.dropdown_open() || self.ui.focus().is_some())
    }

    /// Whether `point` is on what the plain window drew of its own over the content at the last
    /// draw: the host bar, or its open dropdown. Nothing while the plain window isn't shown.
    pub(crate) fn holds_host_ui(&self, point: Point) -> bool {
        let on_dropdown = self
            .popover_rect()
            .is_some_and(|rect| contains(rect, point));
        self.active && (contains(self.bar, point) || on_dropdown)
    }

    /// The open dropdown popover rectangle from the last draw, if open.
    pub(crate) const fn popover_rect(&self) -> Option<Rect> {
        match self.dropdown {
            Dropdown::Open { rect, .. } => Some(rect),
            Dropdown::Closed | Dropdown::WantOpen => None,
        }
    }

    /// The host title-bar `Shells` button rectangle from the last draw, if shown.
    pub(crate) const fn title_bar_shells_rect(&self) -> Option<Rect> {
        self.title_bar_shells
    }

    pub(crate) fn clear_title_bar_shells(&mut self) {
        self.title_bar_shells = None;
    }

    fn update_geometry(&mut self, geom: BarGeometry, lengths: Lengths) {
        self.bar = geom.bar;
        self.origin = geom.origin;
        self.content = geom.content;
        self.lengths = Some(lengths);
        self.title_bar_shells = None;
    }

    /// The host bar rectangle from the last draw, for tests.
    #[cfg(test)]
    pub(crate) const fn bar_rect(&self) -> Rect {
        self.bar
    }
}

impl Windows {
    /// Opens the plain window with its `Shells` menu open in window `key` (ADR 0064).
    ///
    /// Wire this to the window's system menu or custom title-bar `Shells` entry. Works even if
    /// the running shell covers the whole window or ignores input. Returns `false` if `key`
    /// isn't open, or if the app hasn't enabled shells and has no shell plugin loaded.
    pub fn open_shells_menu(&mut self, host: &mut Host, key: WindowKey) -> bool {
        if !self.open.contains_key(&key) {
            return false;
        }
        if !host.uses_shells() {
            if host.installed_shells().is_empty() {
                return false;
            }
            host.stop_shell();
        }
        if let Some(generation) = host.running_shell() {
            self.escape_generation = Some(generation);
        }
        self.sync_shell_state(host, None);
        if let Some(window) = self.open.get_mut(&key) {
            let _ended = end_divider_drag(window, key, host.graph_mut());
            window.panel_state.captured = None;
            window.panel_state.touches.clear();
            window.panel_state.plain.request_open_dropdown();
            window.panel_state.shell.redraw = ShellRedraw::Stale;
        }
        true
    }

    /// The host's title-bar `Shells` button rectangle in window `key` from the last draw, if
    /// shown (when a shell runs and [`set_title_bar`](Self::set_title_bar) gave a title bar).
    #[must_use]
    pub fn title_bar_shells_rect(&self, key: WindowKey) -> Option<Rect> {
        self.open
            .get(&key)?
            .panel_state
            .plain
            .title_bar_shells_rect()
    }

    /// Whether the plain window's `Shells` dropdown menu is open in window `key`.
    #[must_use]
    pub fn shells_menu_open(&self, key: WindowKey) -> bool {
        self.open
            .get(&key)
            .is_some_and(|window| window.panel_state.plain.shells_menu_open())
    }

    /// Which plain-window host bar mode currently applies, if any.
    pub(crate) fn plain_bar_mode<'a>(&self, host: &'a Host) -> Option<PlainBarMode<'a>> {
        let in_escape =
            self.escape_generation.is_some() && self.escape_generation == host.running_shell();
        host.shell_bar_mode(in_escape)
    }

    /// Intercepts input on the host's title-bar `Shells` button or on the plain window's host
    /// bar / open dropdown before any shell, panel or chart sees it.
    ///
    /// Returns [`PlainInputOutcome::Handled`] if the event was consumed and must not continue;
    /// returns [`PlainInputOutcome::PassThrough`] with `redraw` if the pointer merely left the
    /// bar on its way to the content area.
    pub(crate) fn intercept_plain_input(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        input: &Input,
    ) -> PlainInputOutcome {
        let _fonts = host.enter_shell_theme();
        let Some(mode) = self.plain_bar_mode(host) else {
            return match self.intercept_title_bar_shells(host, (key, size), input) {
                Some(routed) => PlainInputOutcome::Handled(routed),
                None => PlainInputOutcome::PassThrough { redraw: false },
            };
        };
        let is_escape = matches!(mode, PlainBarMode::Escape(_));
        let (model, plan, geom, lengths) = {
            let Some(window) = self.open.get_mut(&key) else {
                return PlainInputOutcome::PassThrough { redraw: false };
            };
            let lengths = window
                .panel_state
                .plain
                .lengths
                .clone()
                .unwrap_or_else(Lengths::base);
            let measure = host.measurer();
            let metrics = BarMetrics::of(&lengths, bar_line_height(&lengths, measure));
            let model = BarModel::of(window, host, mode);
            let plan = plan_bar(&model, inner_width(size, metrics), metrics, measure);
            let geom = bar_geometry(size, window.panel_state.shell.title_bar, metrics, plan.rows);
            window
                .panel_state
                .plain
                .update_geometry(geom, lengths.clone());
            if matches!(window.panel_state.plain.dropdown, Dropdown::WantOpen) {
                let tree = model.widget(&plan);
                open_dropdown_now(
                    &mut window.panel_state.plain,
                    &tree,
                    geom.ui_area,
                    (&lengths, measure),
                );
            }
            (model, plan, geom, lengths)
        };
        let bar = BarContext {
            model: &model,
            plan: &plan,
            geom,
            lengths: &lengths,
            is_escape,
        };
        let was_open = self
            .open
            .get(&key)
            .is_some_and(|window| window.panel_state.plain.popover_rect().is_some());
        if was_open {
            let routed = self.open_dropdown_input(host, key, input, &bar);
            return PlainInputOutcome::Handled(routed);
        }
        self.closed_bar_input(host, (key, size), input, &bar)
    }

    fn intercept_title_bar_shells(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        input: &Input,
    ) -> Option<Routed> {
        let rect = self.title_bar_shells_rect(key)?;
        let busy_pointer = self.open.get(&key).is_some_and(|window| {
            window.divider_drag.is_some() || window.panel_state.captured.is_some()
        });
        match input {
            Input::Pointer(event)
                if event.action != PointerAction::Left && contains(rect, event.point) =>
            {
                if event.action == PointerAction::Pressed(PointerButton::Primary) {
                    let _left = self.leave_content_hover(host, (key, size), event.modifiers);
                    let _opened = self.open_shells_menu(host, key);
                    return Some(consumed(true));
                }
                if busy_pointer {
                    return None;
                }
                let left_redraw = self.leave_content_hover(host, (key, size), event.modifiers);
                if let Some(window) = self.open.get_mut(&key) {
                    window.panel_state.cursor = Cursor::Hand;
                }
                Some(consumed(left_redraw))
            }
            Input::Touch(event) if contains(rect, event.point) => {
                if event.phase == TouchPhase::Started {
                    let _opened = self.open_shells_menu(host, key);
                    return Some(consumed(true));
                }
                let captured_touch = self
                    .open
                    .get(&key)
                    .is_some_and(|w| w.panel_state.touches.contains_key(&event.finger));
                if captured_touch {
                    None
                } else {
                    Some(consumed(false))
                }
            }
            Input::Wheel(event) if contains(rect, event.point) => Some(consumed(false)),
            Input::Pointer(_) | Input::Touch(_) | Input::Wheel(_) | Input::Key(_) => None,
        }
    }

    fn open_dropdown_input(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        input: &Input,
        bar: &BarContext<'_>,
    ) -> Routed {
        match input {
            Input::Wheel(_) => consumed(false),
            Input::Pointer(event) => self.open_dropdown_pointer(host, key, event, bar),
            Input::Touch(event) => self.open_dropdown_touch(host, key, event, bar),
            Input::Key(event) => self.open_dropdown_key(host, key, event, bar),
        }
    }

    fn open_dropdown_pointer(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        event: &PointerEvent,
        bar: &BarContext<'_>,
    ) -> Routed {
        let (in_popover, in_bar, was_shells) =
            self.open.get(&key).map_or((false, false, false), |window| {
                let plain = &window.panel_state.plain;
                (
                    plain
                        .popover_rect()
                        .is_some_and(|r| contains(r, event.point)),
                    contains(plain.bar, event.point),
                    plain.is_shells_popover(),
                )
            });
        if matches!(event.action, PointerAction::Pressed(btn) if btn != PointerButton::Primary) {
            if !in_popover && !in_bar {
                if let Some(window) = self.open.get_mut(&key) {
                    window.panel_state.plain.close_dropdown();
                    window.panel_state.cursor = Cursor::Arrow;
                }
                return consumed(true);
            }
            return consumed(false);
        }
        let local = Input::Pointer(PointerEvent {
            point: local_point(bar.geom.origin, event.point),
            ..*event
        });
        let result = self.feed_bar_ui(host, key, &local, bar);
        if let Some(window) = self.open.get_mut(&key) {
            match event.action {
                PointerAction::Pressed(PointerButton::Primary) => {
                    window.panel_state.plain.captured = true;
                }
                PointerAction::Released(PointerButton::Primary) | PointerAction::Left => {
                    window.panel_state.plain.captured = false;
                }
                PointerAction::Moved | PointerAction::Pressed(_) | PointerAction::Released(_) => {}
            }
        }
        self.apply_plain_messages(host, key, &result.messages, &bar.model.shell_choices);
        if bar.is_escape && was_shells && !result.now_open && in_popover {
            self.exit_plain_escape(host);
        }
        consumed(result.redraw)
    }

    fn open_dropdown_touch(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        event: &TouchEvent,
        bar: &BarContext<'_>,
    ) -> Routed {
        let (in_popover, was_shells) = self.open.get_mut(&key).map_or((false, false), |window| {
            track_touch(&mut window.panel_state.plain, event);
            let plain = &window.panel_state.plain;
            (
                plain
                    .popover_rect()
                    .is_some_and(|r| contains(r, event.point)),
                plain.is_shells_popover(),
            )
        });
        let local = Input::Touch(TouchEvent {
            point: local_point(bar.geom.origin, event.point),
            ..*event
        });
        let result = self.feed_bar_ui(host, key, &local, bar);
        self.apply_plain_messages(host, key, &result.messages, &bar.model.shell_choices);
        if bar.is_escape && was_shells && !result.now_open && in_popover {
            self.exit_plain_escape(host);
        }
        consumed(result.redraw)
    }

    fn open_dropdown_key(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        event: &KeyEvent,
        bar: &BarContext<'_>,
    ) -> Routed {
        let was_shells = self
            .open
            .get(&key)
            .is_some_and(|window| window.panel_state.plain.is_shells_popover());
        let result = self.feed_bar_ui(host, key, &Input::Key(event.clone()), bar);
        self.apply_plain_messages(host, key, &result.messages, &bar.model.shell_choices);
        if bar.is_escape
            && was_shells
            && !result.now_open
            && matches!(event.key, Key::Named(NamedKey::Enter | NamedKey::Space))
        {
            self.exit_plain_escape(host);
        }
        consumed(result.redraw)
    }

    fn closed_bar_input(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        input: &Input,
        bar: &BarContext<'_>,
    ) -> PlainInputOutcome {
        match input {
            Input::Pointer(event) => self.closed_bar_pointer(host, (key, size), event, bar),
            Input::Wheel(event) => {
                if contains(bar.geom.bar, event.point) {
                    PlainInputOutcome::Handled(consumed(false))
                } else {
                    PlainInputOutcome::PassThrough { redraw: false }
                }
            }
            Input::Touch(event) => self.closed_bar_touch(host, key, event, bar),
            Input::Key(event) => self.closed_bar_key(host, key, event, bar),
        }
    }

    fn closed_bar_pointer(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        event: &PointerEvent,
        bar: &BarContext<'_>,
    ) -> PlainInputOutcome {
        let (bar_captured, was_in_bar, dragging_divider, panel_captured) = self
            .open
            .get(&key)
            .map_or((false, false, false, false), |window| {
                let plain = &window.panel_state.plain;
                (
                    plain.captured,
                    plain.pointer_in_bar,
                    window.divider_drag.is_some(),
                    window.panel_state.captured.is_some(),
                )
            });
        if dragging_divider
            || (panel_captured && !matches!(event.action, PointerAction::Pressed(_)))
        {
            return PlainInputOutcome::PassThrough { redraw: false };
        }
        let in_bar = event.action != PointerAction::Left && contains(bar.geom.bar, event.point);
        let keep_captured = bar_captured && !matches!(event.action, PointerAction::Pressed(_));
        if keep_captured || in_bar {
            let left_redraw = self.leave_content_hover(host, (key, size), event.modifiers);
            self.update_closed_bar_capture(host, key, event.action, in_bar);
            let local = Input::Pointer(PointerEvent {
                point: local_point(bar.geom.origin, event.point),
                ..*event
            });
            let result = self.feed_bar_ui(host, key, &local, bar);
            self.apply_plain_messages(host, key, &result.messages, &bar.model.shell_choices);
            return PlainInputOutcome::Handled(consumed(result.redraw || left_redraw));
        }
        let mut left_redraw = false;
        if was_in_bar {
            let leave = Input::Pointer(PointerEvent {
                action: PointerAction::Left,
                point: local_point(bar.geom.origin, event.point),
                modifiers: event.modifiers,
            });
            left_redraw = self.feed_bar_ui(host, key, &leave, bar).redraw;
            if let Some(window) = self.open.get_mut(&key) {
                window.panel_state.plain.pointer_in_bar = false;
            }
        }
        if matches!(event.action, PointerAction::Pressed(_))
            && let Some(window) = self.open.get_mut(&key)
        {
            window.panel_state.plain.captured = false;
            window.panel_state.plain.ui.set_focus(None);
        }
        PlainInputOutcome::PassThrough {
            redraw: left_redraw,
        }
    }

    fn update_closed_bar_capture(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        action: PointerAction,
        in_bar: bool,
    ) {
        let Some(window) = self.open.get_mut(&key) else {
            return;
        };
        window.panel_state.plain.pointer_in_bar = in_bar;
        if action == PointerAction::Pressed(PointerButton::Primary) {
            window.panel_state.plain.captured = true;
            let _ended = end_divider_drag(window, key, host.graph_mut());
            window.panel_state.captured = None;
        } else if matches!(
            action,
            PointerAction::Released(PointerButton::Primary) | PointerAction::Left
        ) {
            window.panel_state.plain.captured = false;
        }
    }

    fn closed_bar_touch(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        event: &TouchEvent,
        bar: &BarContext<'_>,
    ) -> PlainInputOutcome {
        let owns = self.open.get(&key).is_some_and(|window| {
            window.panel_state.plain.touch == Some(event.finger)
                || (event.phase == TouchPhase::Started && contains(bar.geom.bar, event.point))
        });
        if !owns {
            if event.phase == TouchPhase::Started
                && let Some(window) = self.open.get_mut(&key)
            {
                window.panel_state.plain.ui.set_focus(None);
            }
            return PlainInputOutcome::PassThrough { redraw: false };
        }
        if let Some(window) = self.open.get_mut(&key) {
            track_touch(&mut window.panel_state.plain, event);
        }
        let local = Input::Touch(TouchEvent {
            point: local_point(bar.geom.origin, event.point),
            ..*event
        });
        let result = self.feed_bar_ui(host, key, &local, bar);
        self.apply_plain_messages(host, key, &result.messages, &bar.model.shell_choices);
        PlainInputOutcome::Handled(consumed(result.redraw))
    }

    fn closed_bar_key(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        event: &KeyEvent,
        bar: &BarContext<'_>,
    ) -> PlainInputOutcome {
        let (bar_focused, panel_focused) = self.open.get(&key).map_or((false, false), |window| {
            (
                window.panel_state.plain.ui.focus().is_some(),
                window.panel_state.focus.is_some(),
            )
        });
        if bar.is_escape
            && event.state == KeyState::Pressed
            && event.key == Key::Named(NamedKey::Escape)
            && (bar_focused || !panel_focused)
        {
            self.exit_plain_escape(host);
            return PlainInputOutcome::Handled(consumed(true));
        }
        if !bar_focused {
            return PlainInputOutcome::PassThrough { redraw: false };
        }
        let result = self.feed_bar_ui(host, key, &Input::Key(event.clone()), bar);
        self.apply_plain_messages(host, key, &result.messages, &bar.model.shell_choices);
        if result.used || result.redraw {
            PlainInputOutcome::Handled(consumed(result.redraw))
        } else {
            PlainInputOutcome::PassThrough { redraw: false }
        }
    }

    fn feed_bar_ui(
        &mut self,
        host: &Host,
        key: WindowKey,
        input: &Input,
        bar: &BarContext<'_>,
    ) -> BarUiResult {
        let Some(window) = self.open.get_mut(&key) else {
            return BarUiResult::default();
        };
        let tree = bar.model.widget(bar.plan);
        let measure = host.measurer();
        let plain = &mut window.panel_state.plain;
        if plain.laid_area != Some(bar.geom.ui_area) {
            drop(plain.ui.view(&tree, bar.geom.ui_area, bar.lengths, measure));
            plain.laid_area = Some(bar.geom.ui_area);
        }
        let response = plain.ui.input(&tree, input, bar.lengths, measure);
        window.panel_state.cursor = crate::form::panel_cursor(response.cursor);
        let frame = plain.ui.view(&tree, bar.geom.ui_area, bar.lengths, measure);
        plain.laid_area = Some(bar.geom.ui_area);
        plain.dropdown = dropdown_from_frame(&frame, plain.ui.focus(), bar.geom.origin);
        BarUiResult {
            messages: response.messages,
            used: response.used,
            redraw: response.redraw,
            now_open: plain.popover_rect().is_some(),
        }
    }

    fn apply_plain_messages(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        messages: &[PlainMessage],
        choices: &[ShellChoice],
    ) {
        for &message in messages {
            match message {
                PlainMessage::Tab(index) => self.switch_plain_tab(host, key, index),
                PlainMessage::Restart => {
                    let _restarted = host.restart_shell_in_place();
                    self.finish_shell_action(host);
                }
                PlainMessage::ResetLayout => {
                    let _reset = host.reset_shell_layout_in_place();
                    self.finish_shell_action(host);
                }
                PlainMessage::Return => self.exit_plain_escape(host),
                PlainMessage::Plugins => self.effects.push(ShellEffect::PluginManager),
                PlainMessage::SelectShell(index) => {
                    if let Some(choice) = choices.get(index).cloned()
                        && host.swap_shell_in_place(&choice)
                    {
                        self.effects.push(ShellEffect::ShellChanged(choice));
                        self.finish_shell_action(host);
                    }
                }
            }
        }
    }

    fn finish_shell_action(&mut self, host: &mut Host) {
        self.escape_generation = None;
        self.close_all_dropdowns();
        self.sync_shell_state(host, None);
        self.mark_all_stale();
    }

    fn switch_plain_tab(&mut self, host: &mut Host, key: WindowKey, index: usize) {
        let Some(window) = self.open.get_mut(&key) else {
            return;
        };
        let target = if index == 0 {
            PlainTab::Charts
        } else {
            window
                .panels
                .get(index - 1)
                .copied()
                .map_or(PlainTab::Charts, PlainTab::Panel)
        };
        if window.panel_state.plain.tab == target {
            return;
        }
        let _ended = end_divider_drag(window, key, host.graph_mut());
        if let Some(old_panel) = window.panel_state.pointer.take() {
            let leave = PointerEvent {
                action: PointerAction::Left,
                point: Point::new(0.0, 0.0),
                modifiers: Modifiers::NONE,
            };
            let _handled = host.panel_input(old_panel, Event::Input(Input::Pointer(leave)));
        }
        window.hovered = None;
        for view in window.views.values_mut() {
            view.forget_pointer();
        }
        window.panel_state.captured = None;
        window.panel_state.touches.clear();
        window.panel_state.cursor = Cursor::Arrow;
        window.panel_state.plain.tab = target;
        window.panel_state.plain.ui.set_focus(None);
        let _moved = move_focus(
            host,
            WindowId(key.0),
            &mut window.panel_state,
            target.panel(),
        );
    }

    pub(super) fn leave_content_hover(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        modifiers: Modifiers,
    ) -> bool {
        let leave = PointerEvent {
            action: PointerAction::Left,
            point: Point::new(0.0, 0.0),
            modifiers,
        };
        let (old_panel, left_shell, left_chart) = {
            let Some(window) = self.open.get_mut(&key) else {
                return false;
            };
            let old_panel = window.panel_state.pointer.take();
            let left_shell = std::mem::take(&mut window.panel_state.shell.pointer);
            let left_chart = clear_hovered_chart(window, host.graph(), &leave, size)
                .ok()
                .flatten();
            (old_panel, left_shell, left_chart)
        };
        let panel_redraw = old_panel
            .and_then(|panel| host.panel_input(panel, Event::Input(Input::Pointer(leave))))
            .is_some_and(|handled| handled.redraw);
        let shell_redraw = left_shell
            && send_to_shell(host, key, Event::Input(Input::Pointer(leave)), None)
                .is_some_and(|(routed, _)| routed.redraw);
        let chart_redraw = if let Some((chart, changed)) = left_chart {
            self.share_crosshair(key, chart, None);
            changed
        } else {
            false
        };
        panel_redraw || shell_redraw || chart_redraw
    }

    fn close_all_dropdowns(&mut self) {
        for window in self.open.values_mut() {
            window.panel_state.plain.close_dropdown();
            window.panel_state.cursor = Cursor::Arrow;
        }
    }

    fn exit_plain_escape(&mut self, host: &mut Host) {
        self.escape_generation = None;
        self.sync_shell_state(host, None);
        self.mark_all_stale();
    }

    fn mark_all_stale(&mut self) {
        for window in self.open.values_mut() {
            window.panel_state.shell.redraw = ShellRedraw::Stale;
        }
    }
}

/// Computes `plain`'s bar and content geometry once for this frame before charts and panels draw.
pub(crate) fn prepare_plain_layout(
    window: &mut ChartWindow,
    host: &Host,
    mode: PlainBarMode<'_>,
    size: LogicalSize<u32>,
    theme: &Theme,
) -> PreparedPlainBar {
    let lengths = Lengths::from_theme(theme);
    let measure = host.measurer();
    let metrics = BarMetrics::of(&lengths, bar_line_height(&lengths, measure));
    let model = BarModel::of(window, host, mode);
    let plan = plan_bar(&model, inner_width(size, metrics), metrics, measure);
    let geom = bar_geometry(size, window.panel_state.shell.title_bar, metrics, plan.rows);
    window
        .panel_state
        .plain
        .update_geometry(geom, lengths.clone());
    PreparedPlainBar {
        geom,
        lengths,
        metrics,
        size,
    }
}

/// Draws the plain window's host bar on surface step 1 and its open dropdown popover on surface
/// step 2, reusing the geometry prepared for this frame.
pub(crate) fn draw_plain_bar(
    window: &mut ChartWindow,
    host: &Host,
    mode: PlainBarMode<'_>,
    prepared: &PreparedPlainBar,
    theme: &Theme,
) -> (Command, Option<Command>) {
    let measure = host.measurer();
    let model = BarModel::of(window, host, mode);
    let layout = plan_bar(
        &model,
        inner_width(prepared.size, prepared.metrics),
        prepared.metrics,
        measure,
    );
    let tree = model.widget(&layout);
    let plain = &mut window.panel_state.plain;
    let geom = prepared.geom;
    if matches!(plain.dropdown, Dropdown::WantOpen) {
        open_dropdown_now(plain, &tree, geom.ui_area, (&prepared.lengths, measure));
    }
    let frame = plain
        .ui
        .view(&tree, geom.ui_area, &prepared.lengths, measure);
    plain.laid_area = Some(geom.ui_area);
    plain.dropdown = dropdown_from_frame(&frame, plain.ui.focus(), geom.origin);
    let bar_cmd = build_bar_command(geom, frame.commands, theme);
    let pop_cmd = frame.popover.map(|pop| {
        let mut commands = pop.commands;
        theme.resolve_tokens(&mut commands, POPOVER_STEP);
        Command::Clip {
            offset: geom.origin,
            // Whole window in post-offset local coordinates (matches `panels.rs`).
            rect: Rect {
                x: -geom.origin.x,
                y: -geom.origin.y,
                width: pixels(prepared.size.width),
                height: pixels(prepared.size.height),
            },
            commands,
        }
    });
    (bar_cmd, pop_cmd)
}

/// Draws the host's title-bar `Shells` entry outside `title_bar`, after every shell item so no
/// shell drawing can cover it (ADR 0064).
pub(crate) fn draw_title_bar_shells(
    title_bar: Rect,
    size: LogicalSize<u32>,
    (theme, measure): (&Theme, &dyn Measure),
    state: &mut PlainState,
) -> Option<Command> {
    if !has_area(title_bar) {
        state.title_bar_shells = None;
        return None;
    }
    let font_size = theme.length(LengthToken::TextSm);
    let pad_y = theme.length(LengthToken::SmallSpace);
    let pad_x = theme.length(LengthToken::MediumSpace);
    let metrics = measure_ui_text(TITLE_BAR_SHELLS_LABEL, font_size, measure);
    let rect = title_bar_shells_rect(
        title_bar,
        size,
        (metrics.advance, metrics.height()),
        (pad_x, pad_y),
    )?;
    state.title_bar_shells = Some(rect);
    Some(title_bar_shells_command(
        rect, font_size, pad_x, &metrics, theme,
    ))
}

/// Messages emitted by the plain window's host bar widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlainMessage {
    Tab(usize),
    Restart,
    ResetLayout,
    Return,
    Plugins,
    SelectShell(usize),
}

/// Lifecycle of an open bar dropdown popover (`Shells` or overflowing `Window tabs`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Dropdown {
    #[default]
    Closed,
    /// Queued to open the `Shells` menu on the next draw or input.
    WantOpen,
    /// Open with its popover rectangle in window pixels and whether it is the `Shells` menu.
    Open { rect: Rect, shells: bool },
}

/// Output of feeding one event to `plain.ui`.
#[derive(Default)]
struct BarUiResult {
    messages: Vec<PlainMessage>,
    used: bool,
    redraw: bool,
    now_open: bool,
}

/// Resolved theme metrics used to size and wrap the plain window's host bar.
#[derive(Clone, Copy, Debug)]
struct BarMetrics {
    line: f32,
    text_size: f32,
    pad_x: f32,
    pad_y: f32,
    gap: f32,
    ring: f32,
    inset: f32,
    border: f32,
    chevron: f32,
}

impl BarMetrics {
    fn of(lengths: &Lengths, line: f32) -> Self {
        let pad_y = lengths.length(LengthToken::SmallSpace);
        let pad_x = lengths.length(LengthToken::MediumSpace);
        Self {
            line,
            text_size: lengths.length(LengthToken::TextMd),
            pad_x,
            pad_y,
            gap: pad_x,
            ring: lengths.length(LengthToken::FocusWidth).max(0.0),
            inset: pad_y,
            border: lengths.length(LengthToken::ThinLineWidth).max(1.0),
            chevron: pad_x,
        }
    }

    fn control_h(self) -> f32 {
        self.line + 2.0 * self.pad_y
    }

    fn dropdown_chrome(self) -> f32 {
        2.0 * self.pad_x + self.pad_y + self.chevron
    }

    fn text_w(self, content: &str, measure: &dyn Measure) -> f32 {
        measure_ui_text(content, self.text_size, measure).advance
    }

    fn button_w(self, label: &str, measure: &dyn Measure) -> f32 {
        self.text_w(label, measure) + 2.0 * self.pad_x
    }

    /// The width of a primary button, whose label `achart-ui` draws in `weight.label`.
    fn primary_button_w(self, label: &str, measure: &dyn Measure) -> f32 {
        let label = measure_in_weight(label, self.text_size, WeightToken::Label, measure);
        label.advance + 2.0 * self.pad_x
    }

    /// The width `achart-ui` gives a segmented control, whose options each have room for their
    /// label in `weight.selected`.
    fn segmented_w(self, options: &[Cow<'_, str>], measure: &dyn Measure) -> f32 {
        let selected_w = |option| {
            measure_in_weight(option, self.text_size, WeightToken::Selected, measure).advance
        };
        options
            .iter()
            .map(|opt| self.text_w(opt, measure).max(selected_w(opt)) + 2.0 * self.pad_x)
            .sum()
    }

    fn dropdown_w(self, options: &[Cow<'_, str>], measure: &dyn Measure) -> f32 {
        let widest = options
            .iter()
            .map(|opt| self.text_w(opt, measure))
            .fold(0.0_f32, f32::max);
        widest + self.dropdown_chrome()
    }
}

/// Geometry of the plain window's top host bar and content area below it.
#[derive(Clone, Copy, Debug)]
struct BarGeometry {
    bar: Rect,
    origin: Point,
    ui_area: UiArea,
    content: Rect,
    inset: f32,
    border: f32,
}

/// Responsive layout plan for one frame of the plain window's host bar.
struct BarPlan {
    rows: u8,
    tabs_as_dropdown: bool,
    tab_labels: Vec<Cow<'static, str>>,
    shell_labels: Vec<Cow<'static, str>>,
    notice: Option<String>,
}

/// Shared bar model, plan, geometry and theme lengths passed through plain-bar input routing.
struct BarContext<'a> {
    model: &'a BarModel,
    plan: &'a BarPlan,
    geom: BarGeometry,
    lengths: &'a Lengths,
    is_escape: bool,
}

/// Model backing the plain window bar's widgets for one window and frame.
struct BarModel {
    tabs: Vec<Cow<'static, str>>,
    selected_tab: usize,
    shell_options: Vec<Cow<'static, str>>,
    shell_choices: Vec<ShellChoice>,
    selected_shell: usize,
    /// The shell that the bar names.
    notice: Option<String>,
    /// Why that shell stopped, if it did.
    why: Option<StopReason>,
    show_recovery: bool,
    show_return: bool,
}

impl BarModel {
    /// What the bar says if it has room.
    fn whole_notice(&self) -> Option<String> {
        let shell = self.notice.as_deref()?;
        Some(notice_text(shell, self.why))
    }

    fn of(window: &ChartWindow, host: &Host, mode: PlainBarMode<'_>) -> Self {
        let mut tabs = Vec::with_capacity(window.panels.len() + 1);
        tabs.push(Cow::Borrowed("Charts"));
        for &node in &window.panels {
            tabs.push(Cow::Owned(panel_tab_label(host, node)));
        }
        let selected_tab = match window.panel_state.plain.tab {
            PlainTab::Charts => 0,
            PlainTab::Panel(node) => window
                .panels
                .iter()
                .position(|&owned| owned == node)
                .map_or(0, |index| index + 1),
        };
        let shells = host.installed_shells();
        let (shell_options, shell_choices, selected_shell) = shell_menu_entries(&shells, mode);
        let (shell, why) = match mode {
            PlainBarMode::None => (None, None),
            PlainBarMode::Failed { shell, why } => (Some(shell), Some(why)),
            PlainBarMode::Escape(shell) => (Some(shell), None),
        };
        Self {
            tabs,
            selected_tab,
            shell_options,
            shell_choices,
            selected_shell,
            notice: shell.map(str::to_owned),
            why,
            show_recovery: why.is_some(),
            show_return: shell.is_some() && why.is_none(),
        }
    }

    fn widget(&self, plan: &BarPlan) -> Widget<'static, PlainMessage> {
        let tabs = if plan.tabs_as_dropdown {
            Widget::dropdown(
                TABS_KEY,
                "Window tabs",
                plan.tab_labels.clone(),
                self.selected_tab,
                PlainMessage::Tab,
            )
        } else {
            Widget::segmented(
                TABS_KEY,
                "Window tabs",
                plan.tab_labels.clone(),
                self.selected_tab,
                PlainMessage::Tab,
            )
        };
        let notice = plan.notice.as_ref().map(|text| {
            let style = if self.show_recovery {
                TextStyle::Warning
            } else {
                TextStyle::Muted
            };
            Widget::styled(text.clone(), style)
        });
        let controls = self.control_widgets(plan);
        if plan.rows == 1 {
            let mut row = Vec::with_capacity(controls.len() + 3);
            row.push(tabs);
            row.push(Widget::Fill);
            if let Some(notice) = notice {
                row.push(notice);
            }
            row.extend(controls);
            Widget::row(row)
        } else {
            let mut top = vec![tabs];
            if let Some(notice) = notice {
                top.push(Widget::Fill);
                top.push(notice);
            }
            let mut bottom = Vec::with_capacity(controls.len() + 1);
            bottom.push(Widget::Fill);
            bottom.extend(controls);
            Widget::column(vec![Widget::row(top), Widget::row(bottom)])
        }
    }

    fn control_widgets(&self, plan: &BarPlan) -> Vec<Widget<'static, PlainMessage>> {
        let mut controls = Vec::new();
        if self.show_recovery {
            controls.push(Widget::Button(Button {
                key: RESTART_KEY,
                label: Cow::Borrowed("Restart"),
                icon: achart_ui::ButtonIcon::None,
                kind: ButtonKind::Primary,
                on_press: Some(PlainMessage::Restart),
            }));
            controls.push(Widget::button(
                RESET_KEY,
                "Reset layout",
                PlainMessage::ResetLayout,
            ));
        }
        if self.show_return {
            controls.push(Widget::button(RETURN_KEY, "Return", PlainMessage::Return));
        }
        controls.push(Widget::dropdown(
            SHELLS_KEY,
            "Shells",
            plan.shell_labels.clone(),
            self.selected_shell,
            PlainMessage::SelectShell,
        ));
        controls.push(Widget::button(
            PLUGINS_KEY,
            PLUGINS_LABEL,
            PlainMessage::Plugins,
        ));
        controls
    }
}

/// Builds the `Shells` dropdown labels, corresponding [`ShellChoice`]s, and selected index.
///
/// If an active/failed shell isn't in `installed`, it gets its own trailing entry rather than
/// colliding with `"None"`, so clicking `"None"` still triggers `SelectShell(None)`.
fn shell_menu_entries(
    installed: &[String],
    mode: PlainBarMode<'_>,
) -> (Vec<Cow<'static, str>>, Vec<ShellChoice>, usize) {
    let mut options: Vec<Cow<'static, str>> = installed.iter().cloned().map(Cow::Owned).collect();
    let mut choices: Vec<ShellChoice> =
        installed.iter().cloned().map(ShellChoice::Plugin).collect();
    let none_index = options.len();
    options.push(Cow::Borrowed("None"));
    choices.push(ShellChoice::None);
    let selected = match mode {
        PlainBarMode::None => none_index,
        PlainBarMode::Failed { shell, .. } | PlainBarMode::Escape(shell) => installed
            .iter()
            .position(|id| id == shell)
            .unwrap_or_else(|| {
                let extra = options.len();
                options.push(Cow::Owned(shell.to_owned()));
                choices.push(ShellChoice::Plugin(shell.to_owned()));
                extra
            }),
    };
    (options, choices, selected)
}

/// Chooses a 1-row or 2-row bar plan that keeps recovery controls inside `[0, inner_w]` and
/// prevents `Widget::Text` from wrapping vertically.
fn plan_bar(model: &BarModel, inner_w: f32, metrics: BarMetrics, measure: &dyn Measure) -> BarPlan {
    let buttons_w = trailing_buttons_width(model, metrics, measure);
    let shells_budget = (inner_w - buttons_w - metrics.gap).max(0.0);
    let (shell_labels, shells_w) =
        fit_dropdown_labels(&model.shell_options, shells_budget, metrics, measure);
    let controls_w = buttons_w + shells_w;
    let notice = model.whole_notice();
    let notice_extra = notice.as_deref().map_or(0.0, |text| {
        metrics.gap + metrics.text_w(text, measure) + 1.0
    });
    let seg_w = metrics.segmented_w(&model.tabs, measure);
    if seg_w + controls_w + 2.0 * metrics.gap + notice_extra <= inner_w {
        return BarPlan {
            rows: 1,
            tabs_as_dropdown: false,
            tab_labels: model.tabs.clone(),
            shell_labels,
            notice,
        };
    }
    if seg_w <= inner_w {
        return two_row_plan(
            model,
            (false, model.tabs.clone(), seg_w),
            shell_labels,
            (inner_w, metrics, measure),
        );
    }
    let (tab_labels, tabs_w) = fit_dropdown_labels(&model.tabs, inner_w, metrics, measure);
    if tabs_w + controls_w + 2.0 * metrics.gap + notice_extra <= inner_w {
        return BarPlan {
            rows: 1,
            tabs_as_dropdown: true,
            tab_labels,
            shell_labels,
            notice,
        };
    }
    two_row_plan(
        model,
        (true, tab_labels, tabs_w),
        shell_labels,
        (inner_w, metrics, measure),
    )
}

/// The width of the bar's buttons beside `Shells`: Plugins, and Return or the recovery buttons.
fn trailing_buttons_width(model: &BarModel, metrics: BarMetrics, measure: &dyn Measure) -> f32 {
    let plugins = metrics.button_w(PLUGINS_LABEL, measure) + metrics.gap;
    plugins + recovery_buttons_width(model, metrics, measure)
}

fn recovery_buttons_width(model: &BarModel, metrics: BarMetrics, measure: &dyn Measure) -> f32 {
    if model.show_recovery {
        metrics.primary_button_w("Restart", measure)
            + metrics.gap
            + metrics.button_w("Reset layout", measure)
            + metrics.gap
    } else if model.show_return {
        metrics.button_w("Return", measure) + metrics.gap
    } else {
        0.0
    }
}

fn two_row_plan(
    model: &BarModel,
    (tabs_as_dropdown, tab_labels, tabs_w): (bool, Vec<Cow<'static, str>>, f32),
    shell_labels: Vec<Cow<'static, str>>,
    (inner_w, metrics, measure): (f32, BarMetrics, &dyn Measure),
) -> BarPlan {
    let rem = inner_w - tabs_w - 2.0 * metrics.gap - 1.0;
    let notice = model
        .notice
        .as_deref()
        .and_then(|shell| fit_notice(shell, model.why, rem, metrics.text_size, measure));
    BarPlan {
        rows: 2,
        tabs_as_dropdown,
        tab_labels,
        shell_labels,
        notice,
    }
}

fn fit_dropdown_labels(
    options: &[Cow<'static, str>],
    budget: f32,
    metrics: BarMetrics,
    measure: &dyn Measure,
) -> (Vec<Cow<'static, str>>, f32) {
    let natural = metrics.dropdown_w(options, measure);
    if natural <= budget {
        return (options.to_vec(), natural);
    }
    let label_budget = (budget - metrics.dropdown_chrome()).max(0.0);
    let fitted: Vec<Cow<'static, str>> = options
        .iter()
        .map(|opt| {
            truncate_to_width(opt, label_budget, metrics.text_size, measure)
                .map_or(Cow::Borrowed(ELLIPSIS), Cow::Owned)
        })
        .collect();
    let width = metrics.dropdown_w(&fitted, measure);
    (fitted, width)
}

/// What the bar says of `shell` and `why` it stopped, no wider than `max_width`. The shell's id is
/// shortened first, since the reason tells the user more.
fn fit_notice(
    shell: &str,
    why: Option<StopReason>,
    max_width: f32,
    size: f32,
    measure: &dyn Measure,
) -> Option<String> {
    let whole = notice_text(shell, why);
    if why.is_none() || measure_ui_text(&whole, size, measure).advance <= max_width {
        return truncate_notice(&whole, max_width, size, measure);
    }
    let reason = notice_text("", why);
    let left = max_width - measure_ui_text(&reason, size, measure).advance;
    let short = truncate_notice(shell, left, size, measure);
    short.map_or_else(
        || truncate_notice(reason.trim_start(), max_width, size, measure),
        |short| Some(format!("{short}{reason}")),
    )
}

/// `shell`, and `why` it stopped after a space.
fn notice_text(shell: &str, why: Option<StopReason>) -> String {
    why.map_or_else(|| shell.to_owned(), |why| format!("{shell} {why}"))
}

fn truncate_notice(text: &str, max_width: f32, size: f32, measure: &dyn Measure) -> Option<String> {
    let fitted = truncate_to_width(text, max_width, size, measure)?;
    (fitted != ELLIPSIS).then_some(fitted)
}

/// Truncates `text` to a single line no wider than `max_width`, appending `"..."` when shortened.
/// Returns `None` if even `"..."` exceeds `max_width`.
fn truncate_to_width(
    text: &str,
    max_width: f32,
    size: f32,
    measure: &dyn Measure,
) -> Option<String> {
    if max_width <= 0.0 {
        return None;
    }
    if measure_ui_text(text, size, measure).advance <= max_width {
        return Some(text.to_owned());
    }
    if measure_ui_text(ELLIPSIS, size, measure).advance > max_width {
        return None;
    }
    let boundaries: Vec<usize> = text
        .char_indices()
        .map(|(index, _)| index)
        .chain(std::iter::once(text.len()))
        .collect();
    let count = boundaries.partition_point(|&end| {
        let prefix = text.get(..end).unwrap_or_default().trim_end();
        measure_ui_text(&format!("{prefix}{ELLIPSIS}"), size, measure).advance <= max_width
    });
    let end = count
        .checked_sub(1)
        .and_then(|idx| boundaries.get(idx).copied())
        .unwrap_or(0);
    let prefix = text.get(..end).unwrap_or_default().trim_end();
    Some(format!("{prefix}{ELLIPSIS}"))
}

fn panel_tab_label(host: &Host, node: NodeId) -> String {
    let title = host.panel_title(node).unwrap_or_default().trim();
    if !title.is_empty() {
        return title.to_owned();
    }
    host.graph()
        .description(node)
        .map_or_else(|| "Panel".to_owned(), |desc| desc.kind.clone())
}

fn measure_ui_text(content: &str, size: f32, measure: &dyn Measure) -> Metrics {
    measure_in_weight(content, size, WeightToken::Text, measure)
}

fn measure_in_weight(
    content: &str,
    size: f32,
    weight: WeightToken,
    measure: &dyn Measure,
) -> Metrics {
    measure.measure(&Run {
        content,
        size,
        font: Font::Token(FontToken::Ui),
        weight: Weight::Token(weight),
    })
}

/// Measures one empty UI line at `TextMd` for sizing the plain window's host bar.
fn bar_line_height(lengths: &Lengths, measure: &dyn Measure) -> f32 {
    measure_ui_text("", lengths.length(LengthToken::TextMd), measure).height()
}

fn inner_width(size: LogicalSize<u32>, metrics: BarMetrics) -> f32 {
    (pixels(size.width) - 2.0 * metrics.inset - 2.0 * metrics.ring).max(0.0)
}

/// Computes the plain window's bar and content rectangles for `size`, `title_bar`, `metrics` and
/// `rows` (`1` or `2`).
fn bar_geometry(
    size: LogicalSize<u32>,
    title_bar: Option<Rect>,
    metrics: BarMetrics,
    rows: u8,
) -> BarGeometry {
    let width = pixels(size.width);
    let height = pixels(size.height);
    let top = title_bar.map_or(0.0, |bar| (bar.y + bar.height).max(0.0).min(height));
    let rows_h = if rows <= 1 {
        metrics.control_h()
    } else {
        2.0 * metrics.control_h() + metrics.gap
    };
    let bar_h = (rows_h + 2.0 * metrics.ring + 2.0 * metrics.inset + metrics.border)
        .min((height - top).max(0.0));
    let bar = Rect {
        x: 0.0,
        y: top,
        width,
        height: bar_h,
    };
    let origin = Point::new(metrics.inset, top + metrics.inset);
    let ui_area = UiArea {
        width: (width - 2.0 * metrics.inset).max(0.0),
        height: (height - origin.y).max(0.0),
        focused: true,
    };
    let content = Rect {
        x: 0.0,
        y: top + bar_h,
        width,
        height: (height - (top + bar_h)).max(0.0),
    };
    BarGeometry {
        bar,
        origin,
        ui_area,
        content,
        inset: metrics.inset,
        border: metrics.border,
    }
}

fn build_bar_command(geom: BarGeometry, ui_commands: Vec<Command>, theme: &Theme) -> Command {
    let local = Rect {
        x: 0.0,
        y: 0.0,
        width: geom.bar.width,
        height: geom.bar.height,
    };
    let mut commands = Vec::new();
    commands.push(Command::FillRects {
        color: Paint::Surface(0),
        rects: vec![local],
    });
    let rule_y = (geom.bar.height - geom.border).max(0.0);
    commands.push(Command::FillRects {
        color: Paint::Token(ColorToken::Border),
        rects: vec![Rect {
            x: 0.0,
            y: rule_y,
            width: geom.bar.width,
            height: geom.border,
        }],
    });
    commands.push(Command::Clip {
        offset: Point::new(geom.inset, geom.inset),
        rect: local,
        commands: ui_commands,
    });
    theme.resolve_tokens(&mut commands, BAR_STEP);
    Command::Clip {
        offset: Point::new(geom.bar.x, geom.bar.y),
        rect: local,
        commands,
    }
}

fn title_bar_shells_rect(
    title_bar: Rect,
    size: LogicalSize<u32>,
    (advance, text_height): (f32, f32),
    (pad_x, pad_y): (f32, f32),
) -> Option<Rect> {
    let width = pixels(size.width);
    let btn_w = advance + 2.0 * pad_x;
    let btn_h = (text_height + pad_y).min(title_bar.height);
    if btn_w <= 0.0 || btn_h <= 0.0 {
        return None;
    }
    let right_start = title_bar.x + title_bar.width + pad_y;
    let x = if right_start + btn_w + pad_y <= width {
        right_start
    } else if title_bar.x >= btn_w + 2.0 * pad_y {
        title_bar.x - btn_w - pad_y
    } else {
        (width - btn_w - pad_y).max(0.0)
    };
    let y = title_bar.y + (title_bar.height - btn_h) * 0.5;
    Some(Rect {
        x,
        y,
        width: btn_w,
        height: btn_h,
    })
}

fn title_bar_shells_command(
    rect: Rect,
    font_size: f32,
    pad_x: f32,
    metrics: &Metrics,
    theme: &Theme,
) -> Command {
    let local = Rect {
        x: 0.0,
        y: 0.0,
        width: rect.width,
        height: rect.height,
    };
    let text_y = (rect.height - metrics.height()) * 0.5 + metrics.ascent;
    let mut commands = vec![
        Command::FillRects {
            color: Paint::Surface(0),
            rects: vec![local],
        },
        Command::StrokeRects {
            stroke: Stroke {
                color: Paint::Token(ColorToken::Border),
                width: Length::Token(LengthToken::ThinLineWidth),
                dash: Dash::SOLID,
            },
            rects: vec![local],
        },
        Command::Text {
            origin: Point::new(pad_x, text_y),
            content: TITLE_BAR_SHELLS_LABEL.into(),
            size: Length::Pixels(font_size),
            color: Paint::Token(ColorToken::Text),
            font: Font::Token(FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        },
    ];
    theme.resolve_tokens(&mut commands, POPOVER_STEP);
    Command::Clip {
        offset: Point::new(rect.x, rect.y),
        rect: local,
        commands,
    }
}

/// Opens the `Shells` dropdown on `plain.ui` cleanly even before the first draw.
fn open_dropdown_now(
    plain: &mut PlainState,
    tree: &Widget<'_, PlainMessage>,
    area: UiArea,
    (lengths, measure): (&Lengths, &dyn Measure),
) {
    // Establish area before feeding input so `achart-ui` lays out at the bar's width.
    let _initial = plain.ui.view(tree, area, lengths, measure);
    plain.ui.set_focus(None);
    plain.ui.set_focus(Some(SHELLS_KEY));
    let enter = Input::Key(KeyEvent {
        key: Key::Named(NamedKey::Enter),
        unmodified: Key::Named(NamedKey::Enter),
        state: KeyState::Pressed,
        modifiers: Modifiers::NONE,
    });
    let _opened = plain.ui.input(tree, &enter, lengths, measure);
    let frame = plain.ui.view(tree, area, lengths, measure);
    plain.laid_area = Some(area);
    plain.dropdown = dropdown_from_frame(&frame, plain.ui.focus(), plain.origin);
}

fn dropdown_from_frame(frame: &UiFrame, focus: Option<UiKey>, origin: Point) -> Dropdown {
    frame
        .popover
        .as_ref()
        .map_or(Dropdown::Closed, |pop| Dropdown::Open {
            rect: offset_rect(pop.rect, origin),
            shells: focus == Some(SHELLS_KEY),
        })
}

const fn consumed(redraw: bool) -> Routed {
    Routed { redraw, used: true }
}

const fn track_touch(plain: &mut PlainState, event: &TouchEvent) {
    plain.touch = match event.phase {
        TouchPhase::Started | TouchPhase::Moved => Some(event.finger),
        TouchPhase::Ended | TouchPhase::Cancelled => None,
    };
}

fn local_point(origin: Point, point: Point) -> Point {
    Point::new(point.x - origin.x, point.y - origin.y)
}

fn offset_rect(rect: Rect, origin: Point) -> Rect {
    Rect {
        x: rect.x + origin.x,
        y: rect.y + origin.y,
        width: rect.width,
        height: rect.height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::Estimate;

    const fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    struct StubMeasure;

    impl Measure for StubMeasure {
        fn measure(&self, _run: &Run<'_>) -> Metrics {
            Metrics {
                advance: 0.0,
                ascent: 11.0,
                descent: 3.0,
                boundaries: Vec::new(),
            }
        }
    }

    #[test]
    fn bar_geometry_sizes_bar_origin_ui_area_and_content() {
        let mut layer = achart_draw::theme::Layer::new("test");
        let focus_w = achart_draw::theme::Token::Length(LengthToken::FocusWidth);
        layer.set(
            focus_w,
            achart_draw::theme::Value::parse_for(focus_w.kind(), "3").unwrap(),
        );
        let lengths = Lengths::from_theme(&Theme::default().with(layer));
        let metrics = BarMetrics::of(&lengths, 20.0);
        let pad_y = lengths.length(LengthToken::SmallSpace);
        let ring = lengths.length(LengthToken::FocusWidth).max(0.0);
        let border = lengths.length(LengthToken::ThinLineWidth).max(1.0);
        assert_eq!(
            bar_line_height(&lengths, &StubMeasure).to_bits(),
            14.0_f32.to_bits()
        );
        let title = rect(100.0, 4.0, 300.0, 26.0);
        let geom = bar_geometry(LogicalSize::new(800, 600), Some(title), metrics, 1);
        let expected_h = 20.0 + 2.0 * pad_y + 2.0 * ring + 2.0 * pad_y + border;
        assert_eq!(geom.bar, rect(0.0, 30.0, 800.0, expected_h));
        assert_eq!(geom.origin, Point::new(pad_y, 30.0 + pad_y));
        assert_eq!(
            geom.ui_area.width.to_bits(),
            (800.0 - 2.0 * pad_y).to_bits()
        );
        assert_eq!(
            geom.ui_area.height.to_bits(),
            (600.0 - (30.0 + pad_y)).to_bits()
        );
        assert_eq!(
            geom.content,
            rect(0.0, 30.0 + expected_h, 800.0, 600.0 - (30.0 + expected_h))
        );
        let two_row = bar_geometry(LogicalSize::new(800, 600), Some(title), metrics, 2);
        let two_row_height =
            2.0 * metrics.control_h() + metrics.gap + 2.0 * ring + 2.0 * pad_y + border;
        assert_eq!(two_row.bar.height.to_bits(), two_row_height.to_bits());
        assert_eq!(
            two_row.content.y.to_bits(),
            (30.0 + two_row_height).to_bits()
        );
        let tiny = bar_geometry(LogicalSize::new(200, 40), Some(title), metrics, 1);
        assert_eq!(tiny.bar.height.to_bits(), 10.0_f32.to_bits());
        assert_eq!(tiny.content.height.to_bits(), 0.0_f32.to_bits());
    }

    #[test]
    fn shown_panel_and_shell_menu_entries_handle_missing_and_empty() {
        let mut state = PlainState::default();
        let node = NodeId::from_index(42);
        state.tab = PlainTab::Panel(node);
        // Zero content rect hides even an owned panel.
        assert!(state.shown_panel(&[node]).is_empty());
        // Owned rect shows panel, unowned hides it.
        state.content = rect(0.0, 30.0, 800.0, 570.0);
        assert_eq!(state.shown_panel(&[node]).len(), 1);
        assert!(state.shown_panel(&[NodeId::from_index(99)]).is_empty());

        let shells = vec!["alpha".to_owned(), "beta".to_owned()];
        let (opts, choices, idx) = shell_menu_entries(&shells, PlainBarMode::None);
        assert_eq!(idx, 2);
        assert_eq!(opts, vec!["alpha", "beta", "None"]);
        assert_eq!(choices[2], ShellChoice::None);

        let (_, _, idx_a) = shell_menu_entries(
            &shells,
            PlainBarMode::Failed {
                shell: "alpha",
                why: StopReason::Crashed,
            },
        );
        assert_eq!(idx_a, 0);
        let (_, _, idx_b) = shell_menu_entries(&shells, PlainBarMode::Escape("beta"));
        assert_eq!(idx_b, 1);

        // A failed shell absent from `installed_shells()` gets a distinct index from `"None"`.
        let (miss_opts, miss_choices, miss_idx) = shell_menu_entries(
            &shells,
            PlainBarMode::Failed {
                shell: "missing",
                why: StopReason::Crashed,
            },
        );
        assert_eq!(miss_idx, 3);
        assert_ne!(miss_idx, 2, "must not collide with None index");
        assert_eq!(miss_opts[2], "None");
        assert_eq!(miss_choices[2], ShellChoice::None);
        assert_eq!(miss_opts[3], "missing");
        assert_eq!(miss_choices[3], ShellChoice::Plugin("missing".to_owned()));
    }

    #[test]
    fn title_bar_shells_rect_places_right_left_edge_and_rejects_empty() {
        let size = LogicalSize::new(800, 600);
        let title = rect(100.0, 10.0, 400.0, 30.0);
        assert_eq!(
            title_bar_shells_rect(title, size, (40.0, 12.0), (8.0, 4.0)),
            Some(rect(504.0, 17.0, 56.0, 16.0))
        );
        // Exact right-edge boundary: right_start=740, 740+56+4=800 fits; 742 overflows to left.
        let right_exact = rect(100.0, 10.0, 636.0, 30.0);
        assert_eq!(
            title_bar_shells_rect(right_exact, size, (40.0, 12.0), (8.0, 4.0)),
            Some(rect(740.0, 17.0, 56.0, 16.0))
        );
        let right_over = rect(100.0, 10.0, 638.0, 30.0);
        assert_eq!(
            title_bar_shells_rect(right_over, size, (40.0, 12.0), (8.0, 4.0)),
            Some(rect(40.0, 17.0, 56.0, 16.0))
        );
        // Exact left-edge boundary: btn_w + 2*pad_y = 64 fits on left; 63 falls back to edge.
        let left_exact = rect(64.0, 10.0, 730.0, 30.0);
        assert_eq!(
            title_bar_shells_rect(left_exact, size, (40.0, 12.0), (8.0, 4.0)),
            Some(rect(4.0, 17.0, 56.0, 16.0))
        );
        let left_short = rect(63.0, 10.0, 730.0, 30.0);
        assert_eq!(
            title_bar_shells_rect(left_short, size, (40.0, 12.0), (8.0, 4.0)),
            Some(rect(740.0, 17.0, 56.0, 16.0))
        );
        assert_eq!(
            title_bar_shells_rect(title, size, (0.0, 12.0), (0.0, 4.0)),
            None
        );
        assert_eq!(
            title_bar_shells_rect(
                rect(100.0, 10.0, 200.0, 0.0),
                size,
                (40.0, 12.0),
                (8.0, 4.0)
            ),
            None
        );
    }

    #[test]
    fn clip_commands_use_post_offset_local_rects_without_double_offset() {
        let right = rect(504.0, 17.0, 56.0, 16.0);
        let metrics = Metrics {
            advance: 40.0,
            ascent: 10.0,
            descent: 2.0,
            boundaries: Vec::new(),
        };
        let cmd = title_bar_shells_command(right, 12.0, 8.0, &metrics, &Theme::default());
        let Command::Clip {
            offset,
            rect: clip_rect,
            commands,
        } = cmd
        else {
            panic!("expected Clip");
        };
        assert_eq!(offset, Point::new(504.0, 17.0));
        assert_eq!(clip_rect, rect(0.0, 0.0, 56.0, 16.0));
        assert_eq!(offset_rect(clip_rect, offset), right);
        let Command::Text { origin, .. } = &commands[2] else {
            panic!("expected Text");
        };
        assert_eq!(*origin, Point::new(8.0, 12.0));

        // Custom title bar offsets `geom.bar.y` to 30.0; clip rect must stay local `(0, 0)`.
        let lengths = Lengths::base();
        let bm = BarMetrics::of(&lengths, 16.0);
        let title = rect(0.0, 0.0, 800.0, 30.0);
        let geom = bar_geometry(LogicalSize::new(800, 600), Some(title), bm, 1);
        let Command::Clip {
            offset: bar_offset,
            rect: bar_clip,
            commands: bar_cmds,
        } = build_bar_command(geom, Vec::new(), &Theme::default())
        else {
            panic!("expected Clip");
        };
        assert_eq!(bar_offset, Point::new(0.0, 30.0));
        assert_eq!(bar_clip, rect(0.0, 0.0, geom.bar.width, geom.bar.height));
        assert_eq!(offset_rect(bar_clip, bar_offset), geom.bar);
        let Command::FillRects { rects, .. } = &bar_cmds[1] else {
            panic!("expected border FillRects");
        };
        assert_eq!(
            rects[0].y.to_bits(),
            (geom.bar.height - geom.border).to_bits()
        );

        assert_eq!(
            local_point(Point::new(10.0, 20.0), Point::new(35.0, 50.0)),
            Point::new(25.0, 30.0)
        );
        assert_eq!(
            offset_rect(rect(2.0, 3.0, 4.0, 5.0), Point::new(10.0, 20.0)),
            rect(12.0, 23.0, 4.0, 5.0)
        );
    }

    #[test]
    fn truncate_to_width_handles_fit_shortening_and_too_narrow() {
        let size = 12.0;
        assert_eq!(truncate_to_width("hello", 0.0, size, &Estimate), None);
        assert_eq!(truncate_to_width("hello", 5.0, size, &Estimate), None);
        assert_eq!(
            truncate_to_width("hello", 100.0, size, &Estimate).as_deref(),
            Some("hello")
        );
        // Exact ellipsis width (3 * 0.6 * 12 = 21.6px) fits "..." but returns None for notices.
        let ellipsis_w = measure_ui_text(ELLIPSIS, size, &Estimate).advance;
        assert_eq!(
            truncate_to_width("abcdefghij", ellipsis_w, size, &Estimate).as_deref(),
            Some("...")
        );
        assert_eq!(
            truncate_notice("abcdefghij", ellipsis_w, size, &Estimate),
            None
        );
        // Each char is 7.2px; 7 chars ("abcd...") = 50.4px <= 52px, 8 chars = 57.6px > 52px.
        assert_eq!(
            truncate_to_width("abcdefghij", 52.0, size, &Estimate).as_deref(),
            Some("abcd...")
        );
        assert_eq!(
            truncate_notice("abcdefghij", 52.0, size, &Estimate).as_deref(),
            Some("abcd...")
        );
    }

    fn distinct_metrics() -> BarMetrics {
        BarMetrics {
            line: 13.0,
            text_size: 10.0,
            pad_x: 7.0,
            pad_y: 3.0,
            gap: 11.0,
            ring: 2.0,
            inset: 5.0,
            border: 1.0,
            chevron: 5.0,
        }
    }

    fn sample_model(
        tabs: &[&'static str],
        shells: &[&'static str],
        notice: Option<&str>,
        recovery_return: (bool, bool),
    ) -> BarModel {
        BarModel {
            tabs: tabs.iter().map(|&s| Cow::Borrowed(s)).collect(),
            selected_tab: 0,
            shell_options: shells.iter().map(|&s| Cow::Borrowed(s)).collect(),
            shell_choices: vec![ShellChoice::None; shells.len()],
            selected_shell: 0,
            notice: notice.map(str::to_owned),
            why: None,
            show_recovery: recovery_return.0,
            show_return: recovery_return.1,
        }
    }

    #[test]
    fn the_planned_tabs_are_as_wide_as_the_ones_drawn() {
        use achart_ui::{Axis, Choices, Gap, Stack};

        let measure = crate::trust::tests::measure();
        let lengths = Lengths::default();
        let options: Vec<Cow<'_, str>> = ["Charts", "Watchlist", "Strategy tester"]
            .map(Cow::Borrowed)
            .to_vec();
        let planned = BarMetrics::of(&lengths, bar_line_height(&lengths, measure))
            .segmented_w(&options, measure);

        let tabs = Widget::<()>::Segmented(Choices {
            key: TABS_KEY,
            options,
            selected: 0,
            sends_shown: false,
            label: Cow::Borrowed("Tabs"),
            on_select: None,
        });
        let row = Widget::Stack(Stack {
            axis: Axis::Row,
            gap: Gap::None,
            padding: Gap::None,
            children: vec![tabs, Widget::Fill],
        });
        let mut ui = Ui::new();
        ui.set_semantic_tree(true);
        let area = UiArea {
            width: 800.0,
            height: 40.0,
            focused: false,
        };
        let frame = ui.view(&row, area, &lengths, measure);
        let mut nodes = vec![frame.semantic.unwrap()];
        while let Some(node) = nodes.pop() {
            if node.id == TABS_KEY.0 {
                let drawn = node.rect.width;
                assert!((drawn - planned).abs() < 0.01, "{drawn} for {planned}");
                return;
            }
            nodes.extend(node.children);
        }
        panic!("no tabs drawn");
    }

    #[test]
    fn the_planned_recovery_buttons_are_as_wide_as_the_ones_drawn() {
        // The real font, because it is wider at a heavier weight.
        let measure = crate::trust::tests::measure();
        let lengths = Lengths::default();
        let metrics = BarMetrics::of(&lengths, bar_line_height(&lengths, measure));
        let model = sample_model(&["Charts"], &["None"], None, (true, false));
        let plan = plan_bar(&model, 800.0, metrics, measure);
        let mut ui = Ui::new();
        ui.set_semantic_tree(true);
        let area = UiArea {
            width: 800.0,
            height: 40.0,
            focused: false,
        };
        let row = Widget::row(model.control_widgets(&plan));
        let frame = ui.view(&row, area, &lengths, measure);
        let mut drawn = 0.0;
        let mut nodes = vec![frame.semantic.unwrap()];
        while let Some(node) = nodes.pop() {
            if [RESTART_KEY.0, RESET_KEY.0].contains(&node.id) {
                drawn += node.rect.width + metrics.gap;
            }
            nodes.extend(node.children);
        }
        let planned = recovery_buttons_width(&model, metrics, measure);
        assert!((drawn - planned).abs() < 0.01, "{drawn} for {planned}");
    }

    #[test]
    fn bar_metrics_and_recovery_widths_match_exact_layout_formulas() {
        let bm = distinct_metrics();
        assert_eq!(bm.dropdown_chrome().to_bits(), 22.0_f32.to_bits());
        assert_eq!(bm.button_w("abcd", &Estimate).to_bits(), 38.0_f32.to_bits());
        assert_eq!(
            bm.segmented_w(&[Cow::Borrowed("ab"), Cow::Borrowed("cde")], &Estimate)
                .to_bits(),
            58.0_f32.to_bits()
        );
        assert_eq!(
            bm.dropdown_w(&[Cow::Borrowed("ab"), Cow::Borrowed("cdef")], &Estimate)
                .to_bits(),
            46.0_f32.to_bits()
        );
        assert_eq!(
            inner_width(LogicalSize::new(100, 50), bm).to_bits(),
            86.0_f32.to_bits()
        );
        let none_model = sample_model(&["Charts"], &["None"], None, (false, false));
        let return_model = sample_model(&["Charts"], &["s"], None, (false, true));
        let recovery_model = sample_model(&["Charts"], &["s"], None, (true, false));
        let plugins = bm.button_w(PLUGINS_LABEL, &Estimate) + bm.gap;
        assert_eq!(
            trailing_buttons_width(&none_model, bm, &Estimate).to_bits(),
            plugins.to_bits(),
            "every bar has Plugins"
        );
        assert_eq!(
            trailing_buttons_width(&return_model, bm, &Estimate).to_bits(),
            (plugins + 61.0).to_bits()
        );
        assert_eq!(
            trailing_buttons_width(&recovery_model, bm, &Estimate).to_bits(),
            (plugins + 164.0).to_bits()
        );
    }

    #[test]
    fn plan_bar_switches_rows_and_truncates_shells_at_exact_boundaries() {
        let bm = distinct_metrics();
        let model = sample_model(
            &["Charts", "Panel1"],
            &["abcdefghij", "None"],
            Some("abcde"),
            (true, false),
        );
        let seg_w = bm.segmented_w(&model.tabs, &Estimate);
        let buttons_w = trailing_buttons_width(&model, bm, &Estimate);
        let shells_w = bm.dropdown_w(&model.shell_options, &Estimate);
        let notice_extra = bm.gap + bm.text_w("abcde", &Estimate) + 1.0;
        let exact_one = seg_w + buttons_w + shells_w + 2.0 * bm.gap + notice_extra;

        let one = plan_bar(&model, exact_one, bm, &Estimate);
        assert_eq!((one.rows, one.tabs_as_dropdown), (1, false));
        assert_eq!(one.notice.as_deref(), Some("abcde"));
        let two = plan_bar(&model, exact_one - 0.5, bm, &Estimate);
        assert_eq!((two.rows, two.tabs_as_dropdown), (2, false));

        // Exact shells budget boundary: `buttons_w + shells_w + gap` keeps label; -0.5 shortens.
        let (untrunc, _) = fit_dropdown_labels(&model.shell_options, shells_w, bm, &Estimate);
        assert_eq!(untrunc[0], "abcdefghij");
        let (trunc, _) = fit_dropdown_labels(&model.shell_options, shells_w - 0.5, bm, &Estimate);
        assert_eq!(trunc[0], "abcdef...");
        let exact_shells = buttons_w + shells_w + bm.gap;
        assert_eq!(
            plan_bar(&model, exact_shells, bm, &Estimate).shell_labels[0],
            "abcdefghij"
        );
        assert_eq!(
            plan_bar(&model, exact_shells - 0.5, bm, &Estimate).shell_labels[0],
            "abcdef..."
        );
    }

    #[test]
    fn a_narrow_bar_shortens_the_shells_id_before_the_reason() {
        let fit = |why, chars: f32| {
            // Each character is 7.2 pixels wide.
            fit_notice("abcdefghij", why, 7.2 * chars + 0.1, 12.0, &Estimate)
        };
        for (chars, says) in [
            (18.0, Some("abcdefghij crashed")),
            (17.0, Some("abcdef... crashed")),
            (12.0, Some("a... crashed")),
            (11.0, Some("crashed")),
            (7.0, Some("crashed")),
            (5.0, Some("cr...")),
            (3.0, None),
        ] {
            let notice = fit(Some(StopReason::Crashed), chars);
            assert_eq!(notice.as_deref(), says, "{chars} characters");
        }
        assert_eq!(fit(None, 7.0).as_deref(), Some("abcd..."), "no reason");
        assert_eq!(fit(None, 2.0), None, "no room at all");
    }

    #[test]
    fn a_failed_shells_reason_counts_for_the_bars_width() {
        let bm = distinct_metrics();
        let mut model = sample_model(&["Charts"], &["s"], Some("abcdefghij"), (true, false));
        model.why = Some(StopReason::Crashed);
        let plan = |width| plan_bar(&model, width, bm, &Estimate);
        let whole = "abcdefghij crashed";
        let row = bm.segmented_w(&model.tabs, &Estimate)
            + trailing_buttons_width(&model, bm, &Estimate)
            + bm.dropdown_w(&model.shell_options, &Estimate)
            + 2.0 * bm.gap;
        let one = plan(row + bm.gap + bm.text_w(whole, &Estimate) + 1.0);
        assert_eq!((one.rows, one.notice.as_deref()), (1, Some(whole)));
        let two = plan(row);
        assert_eq!(two.rows, 2);
        assert!(two.notice.unwrap().ends_with(" crashed"));
    }

    #[test]
    fn two_row_plan_and_overflowing_dropdown_tabs_hit_exact_boundaries() {
        let bm = distinct_metrics();
        let model = sample_model(&["Charts", "Panel1"], &["s"], Some("abcde"), (true, false));
        let seg_w = bm.segmented_w(&model.tabs, &Estimate);
        let fit_w = seg_w + 2.0 * bm.gap + 1.0 + bm.text_w("abcde", &Estimate);
        let p_fit = two_row_plan(
            &model,
            (false, model.tabs.clone(), seg_w),
            model.shell_options.clone(),
            (fit_w, bm, &Estimate),
        );
        assert_eq!(p_fit.notice.as_deref(), Some("abcde"));
        let p_cut = two_row_plan(
            &model,
            (false, model.tabs.clone(), seg_w),
            model.shell_options.clone(),
            (fit_w - 0.5, bm, &Estimate),
        );
        assert_eq!(p_cut.notice.as_deref(), Some("a..."));

        let many = sample_model(
            &[
                "Charts", "TabA", "TabB", "TabC", "TabD", "TabE", "TabF", "TabG", "TabH",
            ],
            &["s"],
            Some("hi"),
            (false, true),
        );
        let tabs_drop_w = bm.dropdown_w(&many.tabs, &Estimate);
        let ctrl_w = trailing_buttons_width(&many, bm, &Estimate)
            + bm.dropdown_w(&many.shell_options, &Estimate);
        let notice_w = bm.gap + bm.text_w("hi", &Estimate) + 1.0;
        let exact_drop_one = tabs_drop_w + ctrl_w + 2.0 * bm.gap + notice_w;
        assert!(bm.segmented_w(&many.tabs, &Estimate) > exact_drop_one);
        let d_one = plan_bar(&many, exact_drop_one, bm, &Estimate);
        assert_eq!((d_one.rows, d_one.tabs_as_dropdown), (1, true));
        let d_two = plan_bar(&many, exact_drop_one - 0.5, bm, &Estimate);
        assert_eq!((d_two.rows, d_two.tabs_as_dropdown), (2, true));
    }
}
