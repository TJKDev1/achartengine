//! A window arranged by the app's shell (ADR 0064): the View the host sends it, the items it
//! answers with, drawing them in order, and where the pointer and the keys go among them.
//!
//! While a shell runs and the escape hatch isn't open, a window takes its arrangement from the
//! shell's last View. When shells are enabled and the shell failed, was set to `"None"`, or the
//! escape hatch is open, the window draws as the plain window with its host bar. Apps that never
//! enable shells use [`Placement`](super::Placement) directly without the host bar.

mod actions;
mod hidden;
mod hovered;
mod plain;

use std::cell::RefCell;
use std::rc::Rc;

use achart_abi::commands::ChartPoint;
use achart_abi::panel::{Cursor, Event, Handled, TextArea};
use achart_abi::shell::{
    Item, KeyboardTarget, LayoutPart, ShellCommand, ShellInput, ShellViewed, WindowChart,
    WindowPanel, WindowView,
};
use achart_core::{ChartId, NodeId, Timestamp, WindowId};
use achart_draw::input::{Input, Key, KeyEvent, KeyState, TextEvent};
use achart_draw::theme::{Layer, Mode, Theme};
use achart_draw::{Command, Point, Rect};
use achart_host::{Invocation, InvokeError, InvokedBy, ShellCallError};
use achart_view::{Area, ChartLayoutError};
use winit::dpi::LogicalSize;

pub(crate) use actions::act_shell_call;
pub use actions::{ShellEffect, TimeframeRefusal, place_palette};
pub use hidden::HiddenPanel;
pub(crate) use hidden::{HiddenMarks, draw_hidden_marks, hidden_marks_input};
pub(crate) use plain::{
    PlainInputOutcome, PlainState, draw_plain_bar, draw_title_bar_shells, prepare_plain_layout,
};

use super::panels::{Shown, contains, has_area, move_focus, pixels};
use super::{
    ChartWindow, PlacedPanel, Routed, WindowError, WindowKey, Windows, end_divider_drag,
    window_area,
};
use crate::host::{PanelTheme, ShellBridge, WasmShell};
use crate::keymap::{CommandRef, Owner, PrimaryModifier};
use crate::{CommandRun, DesktopError, Host, TimeZone};

/// The point and chart of the latest secondary-button press on a chart in a window, which went
/// to the shell so it could open the chart's context menu (ADR 0064). A command the user picks
/// from that menu acts at this point, which the host keeps, never one the shell gives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContextPress {
    /// The chart pressed.
    pub chart: ChartId,
    /// Where the press was, in the window's pixels.
    pub point: Point,
    /// The time of the crosshair under the press, or `None` if the press was off the plot or
    /// the chart has no rows there.
    pub time: Option<Timestamp>,
}

/// What a window keeps of its shell: the items it gives, and the shell's part of the window's
/// pointer and keyboard.
#[derive(Clone, Debug, Default)]
pub(super) struct ShellState {
    /// Which shell the rest was kept of, as [`Host::running_shell`] counts them, or `None` for
    /// none. A window forgets the rest when another shell starts or this one fails.
    pub(super) generation: Option<u64>,
    /// The items of the shell's latest View, or `None` while no shell arranges the window.
    pub(super) arranged: Option<Arranged>,
    /// The part of the title bar the host gives the shell, if the host draws the title bar.
    pub(super) title_bar: Option<Rect>,
    /// Whether the shell has the window's keyboard.
    pub(super) keys: ShellKeys,
    /// The hidden chart the shell gave the keyboard to, as for a tab it is about to show, until
    /// its next View says which charts show or something else takes the keyboard.
    pub(super) asked: Option<ChartId>,
    /// The chart the pointer is over, as the View names it. While the user drags something, it is
    /// the one from before, where [`ChartWindow::hovered`], which has the crosshair, goes with the
    /// pointer.
    pub(super) hovered: Option<ChartId>,
    /// Whether the pointer is over the shell, so it gets [`PointerAction::Left`] when the
    /// pointer goes to an item.
    ///
    /// [`PointerAction::Left`]: achart_draw::input::PointerAction::Left
    pub(super) pointer: bool,
    /// Whether a press landed on the title bar where no region of the shell is, so the window
    /// moves or maximizes, until the loop takes it.
    pub(super) title_bar_press: bool,
    /// The latest secondary-button press on a chart.
    pub(super) context: Option<ContextPress>,
    /// The area of `context.chart` when the secondary-button press landed, so `RunCommand`
    /// resolves the chart point on that chart's scale.
    pub(super) context_area: Option<Area>,
    /// Whether this window forgot a shell since it last drew or
    /// [`Windows::follow_shell`] reported it.
    pub(super) redraw: ShellRedraw,
    /// The resolved draw lists of the shell's drawings, and what they were made from.
    drawn: Option<DrawnShell>,
}

/// Whether the shell has a window's keyboard. [`move_focus`] takes it away, however the shell got
/// it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ShellKeys {
    /// A chart, a panel or nothing has it.
    #[default]
    None,
    /// The window hid its charts while no panel had the keyboard. It ends once a chart shows
    /// again ([`lend_or_take_back_keys`]), and becomes `Held` if the shell asks for the keyboard.
    Lent,
    /// The shell asked for it, or the window has no layout. It ends when something else takes the
    /// keyboard.
    Held,
}

/// Whether a window has drawn since it forgot a shell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ShellRedraw {
    /// Drawn with the current shell (or without one), or already reported by
    /// [`Windows::follow_shell`].
    #[default]
    Drawn,
    /// Forgot a shell and hasn't drawn or been reported yet.
    Stale,
}

impl ShellState {
    /// Whether the shell has the window's keyboard, lent or not.
    pub(super) fn has_keys(&self) -> bool {
        self.keys != ShellKeys::None
    }

    /// Forgets all but the title-bar area, which is the app's, and keeps the rest of the shell
    /// `generation` from now on.
    pub(super) fn forget(&mut self, generation: Option<u64>) {
        *self = Self {
            generation,
            title_bar: self.title_bar,
            ..Self::default()
        };
    }
}

/// A window's items from the shell, as its latest View gave them.
#[derive(Clone, Debug)]
pub(super) struct Arranged {
    pub(super) items: Vec<Item>,
    text_area: Option<TextArea>,
    /// The version of the View that gave them.
    version: u64,
    /// The window's content area and title-bar area when the View was asked.
    pub(super) frame: Frame,
}

/// The parts of a window the shell arranges, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub(super) content: Rect,
    pub(super) title_bar: Option<Rect>,
}

impl Frame {
    /// Whether `point` is in the content area or the title-bar area, where the shell may draw
    /// and take input.
    fn holds(&self, point: Point) -> bool {
        contains(self.content, point) || self.title_bar.is_some_and(|bar| contains(bar, point))
    }

    /// `area` cut to the content area, or to the title-bar area if it has no part in the
    /// content area, so a panel or the charts stay in the parts of the window the shell
    /// arranges, clear of the host's own title-bar controls. An area outside both, or one that
    /// isn't finite or has no width or height, has none.
    fn clamp(&self, area: Rect) -> Rect {
        if !has_area(area) {
            return Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            };
        }
        let content = intersection(area, self.content);
        if has_area(content) {
            return content;
        }
        self.title_bar
            .map(|bar| intersection(area, bar))
            .filter(|&bar| has_area(bar))
            .unwrap_or(content)
    }
}

/// The part of `a` inside `b`, with no width or height if they don't overlap.
fn intersection(a: Rect, b: Rect) -> Rect {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    Rect {
        x,
        y,
        width: (right - x).max(0.0),
        height: (bottom - y).max(0.0),
    }
}

/// The shell's drawings, each resolved in a clip, and what they were resolved from.
#[derive(Clone, Debug)]
struct DrawnShell {
    version: u64,
    /// The layers and mode of the theme they were resolved with.
    layers: Vec<Layer>,
    mode: Mode,
    /// Each item's resolved list, `None` for an item that isn't a drawing.
    items: Vec<Option<Vec<Command>>>,
}

/// What the pointer goes to in a window the shell arranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// The shell: a region of one of its drawings, or a point no item holds.
    Shell,
    /// A panel, by its node.
    Panel(NodeId),
    /// The charts.
    Charts,
}

impl Arranged {
    /// The items of `viewed`, the answer to the View of `version` asked with `frame`, with each
    /// panel's and the charts' area [clamped](Frame::clamp) to the frame.
    fn new(viewed: ShellViewed, version: u64, frame: Frame) -> Self {
        let items = viewed
            .items
            .into_iter()
            .map(|item| match item {
                Item::Charts {
                    area,
                    chart,
                    legend,
                    header_width,
                    by_chart,
                } => Item::Charts {
                    area: frame.clamp(area),
                    chart,
                    legend,
                    header_width,
                    by_chart,
                },
                Item::Panel { node, area, step } => Item::Panel {
                    node,
                    area: frame.clamp(area),
                    step,
                },
                drawing @ Item::Drawing { .. } => drawing,
            })
            .collect();
        Self {
            items,
            text_area: viewed.text_area,
            version,
            frame,
        }
    }

    /// What a pointer event at `point` goes to: the topmost item whose area holds it, a region
    /// of a drawing counting only inside the content and title-bar areas, or the shell.
    pub(super) fn target(&self, point: Point, shown: &[PlacedPanel]) -> Target {
        for item in self.items.iter().rev() {
            match item {
                Item::Drawing { regions, .. } => {
                    if self.frame.holds(point) && regions.iter().any(|&r| contains(r, point)) {
                        return Target::Shell;
                    }
                }
                Item::Charts { area, .. } => {
                    if has_area(*area) && contains(*area, point) {
                        return Target::Charts;
                    }
                }
                Item::Panel { node, .. } => {
                    let shown = shown
                        .iter()
                        .find(|placed| node_number(placed.node) == *node);
                    if let Some(placed) = shown
                        && contains(placed.area, point)
                    {
                        return Target::Panel(placed.node);
                    }
                }
            }
        }
        Target::Shell
    }

    /// Whether the shell has a focused text field, which the paste chord pastes into.
    pub(super) const fn has_text_area(&self) -> bool {
        self.text_area.is_some()
    }

    /// Whether `point` is on the title bar where no region of a drawing is, which moves the
    /// window.
    pub(super) fn on_bare_title_bar(&self, point: Point) -> bool {
        let on_bar = self.frame.title_bar.is_some_and(|bar| contains(bar, point));
        let on_region = self.items.iter().any(|item| match item {
            Item::Drawing { regions, .. } => regions.iter().any(|&r| contains(r, point)),
            Item::Charts { .. } | Item::Panel { .. } => false,
        });
        on_bar && !on_region
    }

    /// The area the charts are shown in, with the chart shown alone, or `None` if the items
    /// hide every chart.
    pub(super) fn charts(&self) -> Option<(Rect, Option<ChartId>)> {
        self.items.iter().find_map(|item| match *item {
            Item::Charts { area, chart, .. } => Some((area, chart)),
            Item::Drawing { .. } | Item::Panel { .. } => None,
        })
    }

    /// Where the legend of the chart `chart` starts, and the width of the shell's header above it,
    /// as the Charts item [`charts`](Self::charts) shows says: by the chart's entry, or for all.
    /// `None` where the chart puts its own.
    pub(super) fn legend(&self, chart: ChartId) -> (Option<Point>, Option<f32>) {
        self.items
            .iter()
            .find_map(|item| match item {
                Item::Charts {
                    legend,
                    header_width,
                    by_chart,
                    ..
                } => {
                    let own = by_chart.iter().find(|header| header.chart == chart);
                    Some(own.map_or((*legend, *header_width), |own| {
                        (own.legend, own.header_width)
                    }))
                }
                Item::Drawing { .. } | Item::Panel { .. } => None,
            })
            .unwrap_or_default()
    }

    /// The panels the items show, bottom first, of those among `owned`.
    pub(super) fn panels(&self, owned: &[NodeId]) -> Vec<PlacedPanel> {
        self.items
            .iter()
            .filter_map(|item| match *item {
                Item::Panel { node, area, step } => {
                    let node = *owned.iter().find(|&&owned| node_number(owned) == node)?;
                    Some(PlacedPanel { node, area, step })
                }
                Item::Drawing { .. } | Item::Charts { .. } => None,
            })
            .collect()
    }
}

/// The number a panel's node goes by in the shell's messages.
pub(super) fn node_number(node: NodeId) -> u64 {
    // A graph holds far fewer than 2^64 nodes.
    u64::try_from(node.index()).unwrap_or(u64::MAX)
}

impl ChartWindow {
    /// Whether the shell arranges the window (false while the plain window is active).
    pub(super) fn arranged(&self) -> Option<&Arranged> {
        (!self.panel_state.plain.is_active())
            .then_some(self.panel_state.shell.arranged.as_ref())
            .flatten()
    }

    /// Whether the window shows the chart `chart`, one of its own.
    fn shows(&self, chart: ChartId) -> bool {
        match self.shown() {
            Some(Shown::Layout) => true,
            Some(Shown::Alone(alone)) => alone == chart,
            None => false,
        }
    }

    /// Settles which chart has the keyboard once a View's answer says which ones show: the one the
    /// shell gave it to, if it shows now, and otherwise the one that has it. A chart shown alone
    /// keeps it when the others come back.
    fn settle_focus(&mut self) {
        let asked = self.panel_state.shell.asked.take();
        let settled = asked
            .filter(|&chart| self.shows(chart))
            .or_else(|| self.focus());
        self.layout_focus = settled.or(self.layout_focus);
    }

    /// The window's content area and title-bar area in a window of `size`: the title-bar area
    /// the host gives the shell, if any, and the rest of the window below it.
    fn frame(&self, size: LogicalSize<u32>) -> Frame {
        let (width, height) = (pixels(size.width), pixels(size.height));
        let title_bar = self.panel_state.shell.title_bar;
        let top = title_bar.map_or(0.0, |bar| (bar.y + bar.height).max(0.0).min(height));
        Frame {
            content: Rect {
                x: 0.0,
                y: top,
                width,
                height: height - top,
            },
            title_bar,
        }
    }

    /// What the window's keyboard goes to, as a View tells the shell, or `None` if nothing
    /// has it, as in a window of panels alone with none focused.
    fn keyboard_target(&self) -> Option<KeyboardTarget> {
        if self.panel_state.shell.has_keys() {
            return Some(KeyboardTarget::Shell);
        }
        match (self.panel_state.focus, self.focus()) {
            (Some(node), _) => Some(KeyboardTarget::Panel(node_number(node))),
            (None, Some(chart)) => Some(KeyboardTarget::Chart(chart)),
            (None, None) => None,
        }
    }
}

impl Windows {
    /// Makes every window forget the items and the input of a shell that no longer runs, or
    /// follow a plain-window mode transition, and returns whether any window hasn't drawn since,
    /// so the app draws them all again. A View that fails the shell while one window draws
    /// clears every window at once, and this still reports the windows that haven't drawn yet,
    /// as in [`MultiWindowApp::delivered`](crate::MultiWindowApp::delivered).
    pub fn follow_shell(&mut self, host: &Host) -> bool {
        let running = host.running_shell();
        if self.escape_generation != running {
            self.escape_generation = None;
        }
        let plain_active = self.plain_bar_mode(host).is_some();
        let mut changed = false;
        for window in self.open.values_mut() {
            let forgot = window.panel_state.follow_shell(running);
            let mode_changed = window.panel_state.follow_plain(plain_active);
            if forgot || mode_changed {
                window.divider_drag = None;
            }
            let stale = std::mem::take(&mut window.panel_state.shell.redraw) == ShellRedraw::Stale;
            changed |= forgot || mode_changed || stale;
        }
        changed
    }

    /// Brings every open window in line with `host`'s running shell and plain-window mode. A
    /// window other than `drawing`, which is drawing now, that forgot a shell or switched mode
    /// is marked stale so [`follow_shell`](Self::follow_shell) asks the app to draw it again.
    pub(super) fn sync_shell_state(&mut self, host: &mut Host, drawing: Option<WindowKey>) {
        let running = host.running_shell();
        if self.escape_generation != running {
            self.escape_generation = None;
        }
        let plain_active = self.plain_bar_mode(host).is_some();
        for (&key, window) in &mut self.open {
            let forgot = window.panel_state.follow_shell(running);
            let mode_changed = window.panel_state.follow_plain(plain_active);
            if forgot || mode_changed {
                let _ended = end_divider_drag(window, key, host.graph_mut());
                if plain_active {
                    sync_plain_focus(host, key, window);
                }
                if drawing != Some(key) {
                    window.panel_state.shell.redraw = ShellRedraw::Stale;
                }
            }
        }
    }

    /// Gives the part of the window `key`'s title bar where the shell may draw, in its pixels,
    /// or takes it away with `None`, as when the host draws the title bar itself
    /// (ADR 0064). The content area the shell arranges is the rest of the window below it.
    /// A press on that part of the title bar that no region of the shell holds moves the window
    /// (see [`take_title_bar_press`](Self::take_title_bar_press)).
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open.
    pub fn set_title_bar(&mut self, key: WindowKey, area: Option<Rect>) -> Result<(), WindowError> {
        let window = self
            .open
            .get_mut(&key)
            .ok_or(WindowError::NoSuchWindow(key))?;
        if window.panel_state.shell.title_bar != area {
            window.panel_state.shell.title_bar = area;
            window.panel_state.plain.clear_title_bar_shells();
        }
        Ok(())
    }

    /// Whether a press landed on the window `key`'s title-bar area where the shell claims no
    /// region since the last call, so the window moves with the pointer, or maximizes on a
    /// double-click, as on a system title bar. [`run_windows`](crate::run_windows) asks after
    /// each input through
    /// [`MultiWindowApp::take_title_bar_press`](crate::MultiWindowApp::take_title_bar_press).
    pub fn take_title_bar_press(&mut self, key: WindowKey) -> bool {
        self.open
            .get_mut(&key)
            .is_some_and(|window| std::mem::take(&mut window.panel_state.shell.title_bar_press))
    }

    /// The latest secondary-button press on a chart of the window `key`, which went to the
    /// shell for the chart's context menu. A command picked from that menu acts there.
    #[must_use]
    pub fn context_press(&self, key: WindowKey) -> Option<ContextPress> {
        self.open.get(&key)?.panel_state.shell.context
    }

    /// Gives the window `key`'s keyboard to `target`: the shell, a panel of the window by its
    /// node's number, or a chart of it (ADR 0064). What had it gets [`TextEvent::FocusLost`]
    /// and what gets it [`TextEvent::FocusGained`], a chart neither. Returns whether the target
    /// changed, so the window draws again. The shell's Keyboard target call comes here.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, [`WindowError::NoSuchPanel`] if
    /// it has no panel with that number, and [`WindowError::Layout`] if it has no such chart.
    /// Nothing changes then.
    pub fn set_keyboard_target(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        target: KeyboardTarget,
    ) -> Result<bool, WindowError> {
        let running = host.running_shell();
        self.sync_shell_state(host, None);
        let plain_active = self.plain_bar_mode(host).is_some();
        let window = self
            .open
            .get_mut(&key)
            .ok_or(WindowError::NoSuchWindow(key))?;
        let id = WindowId(key.0);
        let changed = match target {
            KeyboardTarget::Shell => {
                if running.is_none() || plain_active {
                    return Ok(false);
                }
                if window.panel_state.shell.has_keys() {
                    // It asked for the keyboard now, so it keeps it.
                    window.panel_state.shell.keys = ShellKeys::Held;
                    return Ok(false);
                }
                move_focus(host, id, &mut window.panel_state, None);
                give_shell_keys(host, id, window, ShellKeys::Held);
                true
            }
            KeyboardTarget::Panel(number) => {
                let node = window
                    .panels
                    .iter()
                    .copied()
                    .find(|&node| node_number(node) == number)
                    .ok_or(WindowError::NoSuchPanel(NodeId::from_index(
                        usize::try_from(number).unwrap_or(usize::MAX),
                    )))?;
                move_focus(host, id, &mut window.panel_state, Some(node))
            }
            KeyboardTarget::Chart(chart) => {
                if window.chart(chart).is_none() {
                    return Err(ChartLayoutError::NoSuchChart(chart).into());
                }
                let before = window.focus();
                let moved = move_focus(host, id, &mut window.panel_state, None);
                if window.arranged().is_none() || window.shows(chart) {
                    window.layout_focus = Some(chart);
                } else {
                    // Commands go to it from now on, and it keeps the keyboard if the shell's
                    // next View shows it.
                    window.panel_state.shell.asked = Some(chart);
                }
                moved || window.focus() != before
            }
        };
        self.sync_shell_state(host, None);
        Ok(changed)
    }

    /// Runs the shell's own command `command` in the window `key`, answering any host calls
    /// the shell makes against `host` and `self` (ADR 0064, ADR 0075). Returns whether the
    /// windows should draw again, which they do after a command the shell carried out, one that
    /// made a host call, or one that failed the shell.
    pub fn shell_command(&mut self, host: &mut Host, key: WindowKey, command: &str) -> bool {
        self.sync_shell_state(host, None);
        let request = ShellCommand {
            command: command.to_owned(),
            window: WindowId(key.0),
        };
        host.set_shell_in_command(true);
        let executed = host.without_input(|host| {
            #[cfg(test)]
            host.note_command();
            self.with_shell_bridge(host, |shell| shell.command(request, InvokedBy::User))
        });
        host.set_shell_in_command(false);
        let Some((result, acted)) = executed else {
            return false;
        };
        let redraw = match result {
            Ok(()) => {
                host.invalidate_shell_views();
                true
            }
            Err(error) => acted || matches!(error, ShellCallError::Failed(_)),
        };
        drain_shell_focus(host);
        self.sync_shell_state(host, None);
        redraw
    }

    /// Runs `command`, which the user pressed or picked in the window `key`: the shell's own
    /// in the shell with [`shell_command`](Self::shell_command) so its host calls act on these
    /// windows, and another plugin's on the bus with no point on a chart. The app's command is
    /// left for the app to run.
    ///
    /// # Errors
    ///
    /// The [`InvokeError`] from [`Bus::invoke`](achart_host::Bus::invoke) if the bus refused a
    /// plugin's command, and [`InvokeError::Unavailable`] for a disabled or hidden app or shell command.
    pub fn run_command(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        command: &CommandRef,
    ) -> Result<CommandRun, InvokeError> {
        let Owner::Plugin(plugin) = &command.owner else {
            host.check_command_runs(None, &command.command)?;
            return Ok(CommandRun::App);
        };
        if host.shell() == Some(plugin.as_str()) {
            host.check_command_runs(Some(plugin), &command.command)?;
            let redraw = self.shell_command(host, key, &command.command);
            return Ok(CommandRun::Shell { redraw });
        }
        let invocation = Invocation {
            command: command.command.clone(),
            point: None,
            arguments: None,
        };
        host.bus().invoke(plugin, &invocation, InvokedBy::User)?;
        Ok(CommandRun::Queued)
    }

    /// Sends one event to the shell with the desktop's [`ShellBridge`] attached so any host
    /// calls made during an acting Input mutate `host` and `self` synchronously, then drains
    /// focus events and self-commands queued during the call.
    pub(super) fn send_shell(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        send: ShellSend,
        routed: &mut Routed,
    ) {
        #[cfg(test)]
        host.note_shell_input(&send.event);
        let input = ShellInput {
            window: WindowId(key.0),
            event: send.event,
            chart: send.chart,
        };
        let Some((result, acted)) = self.with_shell_bridge(host, |shell| shell.input(input)) else {
            return;
        };
        let handled = match result {
            Ok(handled) => handled,
            Err(error) => Handled {
                used: false,
                redraw: matches!(error, ShellCallError::Failed(_)),
                wake: false,
                cursor: Cursor::default(),
            },
        };
        if handled.redraw || acted {
            host.invalidate_shell_views();
        }
        routed.redraw |= handled.redraw || acted;
        routed.used |= handled.used;
        if send.pointing
            && let Some(window) = self.open.get_mut(&key)
        {
            window.panel_state.cursor = handled.cursor;
        }
        drain_shell_focus(host);
        self.drain_shell_commands(host);
    }

    /// Moves `host` and `self` into the shell's [`ShellBridge`] for the duration of `run`,
    /// restoring both through a drop guard even if `run` unwinds, and keeping every committed
    /// host call if the shell traps.
    fn with_shell_bridge<R>(
        &mut self,
        host: &mut Host,
        run: impl FnOnce(&mut WasmShell) -> R,
    ) -> Option<(R, bool)> {
        let _fonts = host.enter_shell_theme();
        let (mut shell, bridge) = host.take_shell()?;
        let (result, acted) = match bridge {
            Some(bridge) => {
                let moved_host = std::mem::replace(host, host.placeholder());
                let moved_windows = std::mem::replace(self, Self::placeholder());
                bridge.borrow_mut().attach(moved_host, moved_windows);
                let mut acted = false;
                let result = {
                    let _guard = RestoreGuard {
                        host,
                        windows: self,
                        bridge: Rc::clone(&bridge),
                        acted: &mut acted,
                    };
                    run(&mut shell)
                };
                (result, acted)
            }
            None => (run(&mut shell), false),
        };
        host.restore_shell(shell);
        // A call can change the active tool while the shell is out of the host. Only now
        // can it receive the new Installed without re-entering the plugin.
        if acted {
            host.refresh_installed_states();
        }
        Some((result, acted))
    }

    /// Runs the shell's own command requested via `RunCommand` during an Input, if any, unless
    /// the shell has since failed or the window was closed.
    fn drain_shell_commands(&mut self, host: &mut Host) {
        let Some(command) = host.take_pending_shell_command() else {
            return;
        };
        let key = WindowKey(command.window.0);
        if self.open.contains_key(&key) {
            let _redraw = self.shell_command(host, key, &command.command);
        }
    }

    /// The [`ChartPoint`] of the latest secondary-button press on a chart in window `key`,
    /// resolved on that chart's scale after updating its series. Never comes from the shell.
    pub(super) fn context_chart_point(
        &mut self,
        host: &mut Host,
        key: WindowKey,
    ) -> Option<ChartPoint> {
        let (context, area) = {
            let window = self.open.get(&key)?;
            let context = window.panel_state.shell.context?;
            let area = window.panel_state.shell.context_area?;
            window.chart(context.chart)?;
            (context, area)
        };
        host.before_frame(&[context.chart]);
        let window = self.open.get(&key)?;
        let chart = window.chart(context.chart)?;
        let view = window.views.get(&context.chart)?;
        let (graph, series) = host.draw_parts();
        let plot = view
            .point_at((graph, series), (context.chart, chart), area, context.point)
            .ok()??;
        Some(ChartPoint {
            time: plot.time,
            price: plot.value?,
        })
    }

    /// The draw list for the window `key`, of `size`, with `theme`, the app's theme under the
    /// window's own layer: everything the app shows in it but its own marks and screens, which
    /// it draws after. The shell's drawings resolve with `theme` alone, as the shell laid them
    /// out with its lengths; the charts and panels add the window's layer.
    ///
    /// The host gets the series on the window's charts ready first
    /// ([`Host::before_frame`]). While a shell runs, the window shows the items of its latest
    /// View, asking for one when something the View lists changed or an Input asked for a
    /// redraw: each drawing in a clip to the content and title-bar areas, the charts in their
    /// area, the whole layout with its dividers or one chart alone, and each panel in its area,
    /// in the order of the items, and the focused panel's popover above them all. A chart or
    /// panel the items leave out is hidden and keeps running. When shells are enabled and the
    /// shell failed, was set to `"None"`, or the escape hatch is open, the window draws as the
    /// plain window with its host bar above the charts or active panel tab. Apps that never
    /// enable shells draw as [`Placement`](super::Placement) says.
    ///
    /// Use this call for drawing tools. It draws their overlays and keeps the pane frames
    /// for input. [`draw`](Self::draw) and [`draw_measured`](Self::draw_measured) skip both.
    ///
    /// # Errors
    ///
    /// As [`draw`](Self::draw).
    pub fn draw_window(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        size: LogicalSize<u32>,
        theme: &Theme,
    ) -> Result<Vec<Command>, DesktopError> {
        let _fonts = host.enter_theme(theme);
        host.record_shell_theme(theme);
        self.sync_shell_state(host, Some(key));
        host.before_frame(&self.shown_charts(key));
        if self.plain_bar_mode(host).is_none() {
            self.arrange(host, key, size, theme);
        } else if let Some(window) = self.open.get_mut(&key) {
            window.panel_state.shell.redraw = ShellRedraw::Drawn;
        }
        if self.plain_bar_mode(host).is_some() {
            return self.draw_plain_window(host, key, size, theme);
        }
        let charts = self.window_charts(host, key, size, theme)?;
        let (panels, popover) = self.panel_lists(host, key, size, theme);
        let hidden = self.hidden_privileged_panels(host, key);
        let shell_running = host.running_shell().is_some();
        let Some(window) = self.open.get_mut(&key) else {
            return Ok(Vec::new());
        };
        let mut commands = match window.panel_state.shell.arranged.as_ref() {
            None => {
                let mut commands = charts;
                commands.extend(panels.into_iter().map(|(_, panel)| panel));
                commands.extend(popover);
                commands
            }
            Some(arranged) => {
                // The app's theme, whose lengths the shell's Theme carried, so the drawings line up
                // with how it laid them out, whatever the window's own layer sets (ADR 0064).
                let drawn = drawn_shell(&mut window.panel_state.shell.drawn, arranged, theme);
                compose_arranged(arranged, drawn, charts, panels, popover)
            }
        };
        let title_bar = window.panel_state.shell.title_bar;
        let shells_cmd = if shell_running && let Some(bar) = title_bar {
            draw_title_bar_shells(
                bar,
                size,
                (theme, host.measurer()),
                &mut window.panel_state.plain,
            )
        } else {
            window.panel_state.plain.clear_title_bar_shells();
            None
        };
        let reserved = window.panel_state.plain.title_bar_shells_rect();
        commands.extend(draw_hidden_marks(
            &hidden,
            (title_bar, size, reserved),
            (theme, host.measurer()),
            &mut window.panel_state.hidden_marks,
        ));
        commands.extend(shells_cmd);
        Ok(commands)
    }

    fn window_charts(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        size: LogicalSize<u32>,
        theme: &Theme,
    ) -> Result<Vec<Command>, DesktopError> {
        self.forget_gone_panes(host);
        let mut charts = {
            let (graph, series, measure, drawings) = host.window_draw_parts();
            self.draw_charts(
                (graph, series),
                (key, size),
                Some((theme, measure)),
                drawings,
            )?
        };
        charts.extend(self.draw_empty_states(host, key, size, theme));
        Ok(charts)
    }

    /// Draws the plain window: content area below the host bar (charts or active panel tab),
    /// then the host bar on surface step 1, and its open dropdown popover on step 2.
    fn draw_plain_window(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        size: LogicalSize<u32>,
        theme: &Theme,
    ) -> Result<Vec<Command>, DesktopError> {
        let prepared = {
            let Some(mode) = self.plain_bar_mode(host) else {
                return Ok(Vec::new());
            };
            let Some(window) = self.open.get_mut(&key) else {
                return Ok(Vec::new());
            };
            window.panel_state.hidden_marks.clear();
            prepare_plain_layout(window, host, mode, size, theme)
        };
        let charts = self.window_charts(host, key, size, theme)?;
        let (panels, panel_popover) = self.panel_lists(host, key, size, theme);
        let Some(mode) = self.plain_bar_mode(host) else {
            return Ok(Vec::new());
        };
        let Some(window) = self.open.get_mut(&key) else {
            return Ok(Vec::new());
        };
        let (bar_cmd, dropdown_popover) = draw_plain_bar(window, host, mode, &prepared, theme);
        let mut commands = charts;
        commands.extend(panels.into_iter().map(|(_, panel)| panel));
        commands.extend(panel_popover);
        commands.push(bar_cmd);
        commands.extend(dropdown_popover);
        Ok(commands)
    }

    /// Asks the shell for the window `key`'s items, if a shell runs and something it would
    /// list changed, and keeps them.
    fn arrange(&mut self, host: &mut Host, key: WindowKey, size: LogicalSize<u32>, app: &Theme) {
        let told_of = |windows: &Self| {
            let window = windows.open.get(&key)?;
            Some((window.focus(), window.keyboard_target()))
        };
        let told = told_of(self);
        self.ask_shell(host, key, size, app);
        // The items can make another chart the active one, as when they show one alone. The shell
        // hears of that now, not a frame late, but only once: it might answer with yet another.
        if told_of(self) != told {
            self.ask_shell(host, key, size, app);
        }
    }

    /// Asks the shell once, as [`arrange`](Self::arrange) says, and gives the keyboard to what its
    /// answer shows. Without a running shell, or once the View fails it, the window forgets what it
    /// kept of the shell.
    fn ask_shell(&mut self, host: &mut Host, key: WindowKey, size: LogicalSize<u32>, app: &Theme) {
        let running = host.running_shell();
        self.sync_shell_state(host, Some(key));
        let zone = self.zone.clone();
        let Some(window) = self.open.get_mut(&key) else {
            return;
        };
        window.panel_state.shell.redraw = ShellRedraw::Drawn;
        // Without a layout no answer can show a chart, so the shell gets the keyboard now and its
        // first View says so. With one, only the answer tells whether the charts are hidden.
        if running.is_some() && window.keyboard_target().is_none() && window.layout.is_none() {
            give_shell_keys(host, WindowId(key.0), window, ShellKeys::Held);
        }
        let viewed = running
            .map(|_| window_view(window, host, (key, size), &zone))
            .and_then(|view| {
                let frame = Frame {
                    content: view.content,
                    title_bar: view.title_bar,
                };
                let theme = PanelTheme::of(app, host.measure_generation());
                let shell = host.shell_view(&theme, view)?;
                Some((shell.viewed.clone(), shell.version, frame))
            });
        // A View that failed the shell, or the FocusGained before it, fails it in every window.
        self.sync_shell_state(host, Some(key));
        let Some(window) = self.open.get_mut(&key) else {
            return;
        };
        let Some((viewed, version, frame)) = viewed else {
            return;
        };
        let kept = window.panel_state.shell.arranged.as_ref();
        let new = kept.is_none_or(|kept| kept.version != version);
        let new = new.then(|| Arranged::new(viewed, version, frame));
        follow_answer(host, WindowId(key.0), window, new);
        self.sync_shell_state(host, Some(key));
    }

    /// The shell's focused text field and caret in the window `key`, if the window has the
    /// system's keyboard. Callers check [`PanelState::shell_keys`] first.
    pub(super) fn shell_text_area(&self, key: WindowKey) -> Option<TextArea> {
        let window = self.open.get(&key)?;
        let state = &window.panel_state;
        if state.inactive {
            return None;
        }
        state.shell.arranged.as_ref()?.text_area
    }
}

/// The View of `window`, the window `key` of `size`, as the shell gets it: its frame, its charts
/// in the layout's order with their symbols, readouts and parts of the layout, its panels with their
/// titles, which chart is active, what has the keyboard, and `zone`, the time zone its charts show
/// times in.
fn window_view(
    window: &ChartWindow,
    host: &mut Host,
    (key, size): (WindowKey, LogicalSize<u32>),
    zone: &TimeZone,
) -> WindowView {
    let frame = window.frame(size);
    // Read before `draw_parts` borrows the host: one entry a chart, in layout order, because
    // `charts` below walks the same layout.
    let mut sources = window
        .layout
        .iter()
        .flat_map(|layout| layout.charts())
        .map(|(id, chart)| {
            let pane = chart.panes.panes().first()?;
            host.chart_source(id, pane.id)
        })
        .collect::<Vec<_>>()
        .into_iter();
    let (graph, series) = host.draw_parts();
    let charts = window
        .layout
        .iter()
        .flat_map(|layout| {
            // Both in the layout's order.
            let parts = LayoutPart::of_layout(layout);
            layout.charts().into_iter().zip(parts)
        })
        .map(|((id, chart), (_, part))| {
            let state = graph.chart(id);
            // A hidden chart's readout reads its last row: no crosshair is on it.
            let area = window.area(id, size).unwrap_or_else(|| window_area(size));
            let readout = window
                .views
                .get(&id)
                .and_then(|view| view.readout((graph, series), (id, chart), area).ok())
                .flatten();
            WindowChart {
                id,
                symbol: state.map(|state| state.symbol.clone()).unwrap_or_default(),
                timeframe: state
                    .map(|state| state.timeframe.clone())
                    .unwrap_or_default(),
                link: chart.link,
                readout,
                source: sources.next().flatten(),
                part,
            }
        })
        .collect();
    // Nothing has the keyboard once the chart shown alone is closed, until this View's answer says
    // which charts show. The shell doesn't have it either, so the View names the chart that has it if
    // the layout shows.
    let keyboard = window.keyboard_target();
    let next = window.layout_focus.filter(|_| keyboard.is_none());
    WindowView {
        window: WindowId(key.0),
        width: pixels(size.width),
        height: pixels(size.height),
        content: frame.content,
        title_bar: frame.title_bar,
        charts,
        panels: window_panels(window, host),
        active: window.focus().or(next),
        hovered: window.panel_state.shell.hovered,
        // `ask_shell` gave the shell the keyboard of a window without charts.
        keyboard: keyboard
            .or(next.map(KeyboardTarget::Chart))
            .unwrap_or(KeyboardTarget::Shell),
        zone: zone.label(host.stepped_at()),
    }
}

/// The panels of `window`, with the titles from their last Views.
fn window_panels(window: &ChartWindow, host: &Host) -> Vec<WindowPanel> {
    window
        .panels
        .iter()
        .map(|&node| WindowPanel {
            node: node_number(node),
            plugin: host
                .graph()
                .description(node)
                .map(|description| description.kind.clone())
                .unwrap_or_default(),
            title: host.panel_title(node).unwrap_or_default().to_owned(),
        })
        .collect()
}

/// The shell's drawings of `arranged`, each resolved with `theme` on its step in a clip to the
/// content area and one to the title-bar area, made again only when the items or the theme
/// changed.
fn drawn_shell<'a>(
    drawn: &'a mut Option<DrawnShell>,
    arranged: &Arranged,
    theme: &Theme,
) -> &'a DrawnShell {
    let kept = drawn.take().filter(|kept| {
        kept.version == arranged.version
            && kept.mode == theme.mode()
            && kept.layers == theme.layers()
    });
    drawn.insert(kept.unwrap_or_else(|| {
        DrawnShell {
            version: arranged.version,
            layers: theme.layers().to_vec(),
            mode: theme.mode(),
            items: arranged
                .items
                .iter()
                .map(|item| match item {
                    Item::Drawing { step, commands, .. } => {
                        let mut list = commands.clone();
                        theme.resolve_tokens(&mut list, *step);
                        let frame = arranged.frame;
                        let clips = core::iter::once(frame.content).chain(frame.title_bar);
                        Some(
                            clips
                                .map(|rect| Command::Clip {
                                    offset: Point::new(0.0, 0.0),
                                    rect,
                                    commands: list.clone(),
                                })
                                .collect(),
                        )
                    }
                    Item::Charts { .. } | Item::Panel { .. } => None,
                })
                .collect(),
        }
    }))
}

/// An input event queued to be sent to the shell once the borrow on `Windows::open` drops.
#[derive(Clone, Debug)]
pub(super) struct ShellSend {
    pub(super) event: Event,
    pub(super) chart: Option<ChartId>,
    pub(super) pointing: bool,
}

/// Restores `host` and `windows` from `bridge` on drop, even if a call panics.
struct RestoreGuard<'a> {
    host: &'a mut Host,
    windows: &'a mut Windows,
    bridge: Rc<RefCell<ShellBridge>>,
    acted: &'a mut bool,
}

impl Drop for RestoreGuard<'_> {
    fn drop(&mut self) {
        if let Some((host, windows, acted)) = self.bridge.borrow_mut().detach() {
            *self.host = host;
            *self.windows = windows;
            *self.acted = acted;
        }
    }
}

/// Sends any focus events queued while the shell was executing WASM (for example by
/// `KeyboardTarget`).
fn drain_shell_focus(host: &mut Host) {
    for focus in host.take_pending_shell_focus() {
        let _handled = host.shell_input(focus);
    }
}

/// Assembles a shell-arranged window's draw list in item order, with `popover` on top.
fn compose_arranged(
    arranged: &Arranged,
    drawn: &DrawnShell,
    charts: Vec<Command>,
    panels: Vec<(NodeId, Command)>,
    popover: Option<Command>,
) -> Vec<Command> {
    let mut charts = Some(charts);
    let mut panels: Vec<Option<(NodeId, Command)>> = panels.into_iter().map(Some).collect();
    let mut commands = Vec::new();
    for (item, resolved) in arranged.items.iter().zip(&drawn.items) {
        match item {
            Item::Drawing { .. } => commands.extend(resolved.iter().flatten().cloned()),
            Item::Charts { area, .. } => commands.push(Command::Clip {
                offset: Point::new(0.0, 0.0),
                rect: *area,
                commands: charts.take().unwrap_or_default(),
            }),
            Item::Panel { node, .. } => {
                let panel = panels
                    .iter_mut()
                    .find_map(|panel| panel.take_if(|(shown, _)| node_number(*shown) == *node));
                commands.extend(panel.map(|(_, list)| list));
            }
        }
    }
    commands.extend(popover);
    commands
}

/// Moves panel focus to the active plain-window tab's panel (or none for `Charts`) when entering
/// plain-window mode, so hidden panels receive `FocusLost` right away.
fn sync_plain_focus(host: &mut Host, key: WindowKey, window: &mut ChartWindow) {
    let target = window.panel_state.plain.tab().panel();
    if window.panel_state.focus != target {
        let _moved = move_focus(host, WindowId(key.0), &mut window.panel_state, target);
    }
}

/// Follows the shell's answer to a View, whose items are `new` unless the window has them already.
/// A panel they hide loses the keyboard, and so does a chart they hide, to the one they show alone.
fn follow_answer(host: &mut Host, id: WindowId, window: &mut ChartWindow, new: Option<Arranged>) {
    if let Some(arranged) = new {
        window.panel_state.shell.arranged = Some(arranged);
        // Panels now shown immediately drop their title-bar hidden marks.
        let shown = window.shown_panels();
        window.panel_state.hidden_marks.hide_only(&shown);
        if let Some(focus) = window.panel_state.focus
            && !shown.iter().any(|placed| placed.node == focus)
        {
            move_focus(host, id, &mut window.panel_state, None);
        }
    }
    window.settle_focus();
    lend_or_take_back_keys(host, id, window);
}

/// Lends the shell the keyboard while the window hides its charts and no panel has it, and
/// takes it back once a chart is shown, unless the shell has asked for it since.
fn lend_or_take_back_keys(host: &mut Host, id: WindowId, window: &mut ChartWindow) {
    if window.keyboard_target().is_none() {
        give_shell_keys(host, id, window, ShellKeys::Lent);
    } else if window.panel_state.shell.keys == ShellKeys::Lent && window.focus().is_some() {
        move_focus(host, id, &mut window.panel_state, None);
    }
}

/// Gives the shell the window's keyboard as `keys` says, with [`TextEvent::FocusGained`].
fn give_shell_keys(
    host: &mut Host,
    window: WindowId,
    chart_window: &mut ChartWindow,
    keys: ShellKeys,
) {
    let state = &mut chart_window.panel_state;
    state.shell.keys = keys;
    let _handled = host.shell_input(ShellInput {
        window,
        event: Event::Text(TextEvent::FocusGained),
        chart: None,
    });
}

/// Sends a non-acting event (such as `PointerAction::Left` or `FocusLost`) in the window `key`
/// to the shell, without attaching the [`ShellBridge`]. `None` if no shell runs.
pub(super) fn send_to_shell(
    host: &mut Host,
    key: WindowKey,
    event: Event,
    chart: Option<ChartId>,
) -> Option<(Routed, Cursor)> {
    let handled = host.shell_input(ShellInput {
        window: WindowId(key.0),
        event,
        chart,
    })?;
    let routed = Routed {
        redraw: handled.redraw,
        used: handled.used,
    };
    Some((routed, handled.cursor))
}

/// Whether `input` is the platform's paste chord pressed: the primary modifier and V, and no
/// other modifier.
pub(super) fn is_paste(input: &Input) -> bool {
    is_paste_on(input, PrimaryModifier::of_this_platform())
}

/// Whether `input` is the paste chord pressed on a platform whose primary modifier is `primary`.
fn is_paste_on(input: &Input, primary: PrimaryModifier) -> bool {
    let Input::Key(KeyEvent {
        unmodified,
        state,
        modifiers,
        ..
    }) = input
    else {
        return false;
    };
    let primary = match primary {
        PrimaryModifier::Control => modifiers.control && !modifiers.meta,
        PrimaryModifier::Meta => modifiers.meta && !modifiers.control,
    };
    let v = matches!(unmodified, Key::Character(text) if text.eq_ignore_ascii_case("v"));
    matches!(state, KeyState::Pressed) && primary && !modifiers.alt && !modifiers.shift && v
}

#[cfg(test)]
mod tests;
