//! Answering the shell's host calls, 17 to 33, 36 and 39 (ADR 0064, ADR 0075).
//!
//! Each call runs synchronously while the shell handles an acting Input or one of its commands.
//! Calls that change windows, panels, charts or settings go through [`Windows`] and [`Host`]
//! using ADR 0062's typed host edits and `#317`'s layout app edits; calls that ask the app to
//! run an app command, open a settings form, open the plugin manager, start an install or open
//! the command palette record a [`ShellEffect`] for the app to take with
//! [`Windows::take_shell_effects`].

use achart_abi::commands::{ChartPoint, MenuContext};
use achart_abi::palette::Scope;
use achart_abi::shell::{
    CommandName, FormView, KeyboardTarget, SettingsTarget, SettingsVariant, ShellCall,
    ShellCallAnswer, ShellCommand,
};
use achart_abi::{ErrorKind, HostError};
use achart_chart::ChartView;
use achart_core::{ChartId, NodeId, Owner, WindowId};
use achart_draw::Rect;
use achart_host::{Invocation, InvokedBy, View};
use achart_view::{Beside, Chart, Direction, Place};
use winit::dpi::PhysicalSize;

use super::node_number;
use crate::host::cut_error;
use crate::keymap::ReservedAction;
use crate::shell::ShellChoice;
use crate::windows::panels::{panel_closed_effect, pixels};
use crate::windows::{NewChart, SymbolChanged, WindowError, WindowKey, Windows};
use crate::{
    ChartTypeError, DesktopError, EntryError, Host, LayerTarget, OpenedEntry, StackError, Subject,
    TargetScope, TimeframeOutcome, Variant,
};

/// Something the app should act on — recorded by a shell's host calls, by the plain window's
/// `Shells` menu ([`ShellEffect::ShellChanged`]), or by a host-reserved chord
/// ([`ShellEffect::Reserved`]) — while [`Windows::input`], [`Windows::text`],
/// [`Windows::shell_command`] or [`Windows::run_command`] ran (ADR 0064).
///
/// The app takes them with [`Windows::take_shell_effects`] after each call.
#[derive(Clone, Debug, PartialEq)]
pub enum ShellEffect {
    /// The shell opened a window with a new chart (`OpenWindow`).
    WindowOpened {
        /// The new window.
        window: WindowKey,
        /// The window's initial chart.
        chart: ChartId,
    },
    /// The shell split a chart (`SplitChart`).
    ChartSplit {
        /// The window holding both charts.
        window: WindowKey,
        /// The new chart.
        chart: ChartId,
        /// The chart it was split from.
        from: ChartId,
    },
    /// The shell opened a panel (`OpenPanel`). To add what the panel shows, such as a source it
    /// owns, in the same undo step, the app reopens that step
    /// ([`Graph::reopen_step`](achart_core::Graph::reopen_step), ADR 0098).
    PanelOpened {
        /// The window it opened in.
        window: WindowKey,
        /// The panel's node.
        node: NodeId,
        /// The panel's plugin.
        plugin: String,
    },
    /// A panel closed without the app closing it: the shell closed it (`ClosePanel`) or its
    /// window (`CloseWindow`), or the user pressed Close on the notice of a failed panel. The
    /// nodes it owned went in the same undo step, and the app can reopen that step as after
    /// [`PanelOpened`](Self::PanelOpened).
    PanelClosed {
        /// The window it was in, which may have closed with it.
        window: WindowKey,
        /// The node it had.
        node: NodeId,
        /// The panel's plugin.
        plugin: String,
    },
    /// The shell changed a chart's symbol (`SetSymbol`), including each chart linked to it.
    SymbolChanged(SymbolChanged),
    /// The shell changed a chart's timeframe (`SetTimeframe`), and the chart's source loads it.
    TimeframeChanged {
        /// The window the chart is in.
        window: WindowKey,
        /// The chart.
        chart: ChartId,
        /// Its timeframe before the change.
        old: String,
        /// The source that loads the new one, and the wires that no longer fit.
        opened: OpenedEntry,
    },
    /// The shell asked for another timeframe (`SetTimeframe`) on a chart with no source, or with
    /// one whose settings don't mark the one that picks it ([`TimeframeOutcome::LeftToApp`]). Nothing
    /// changed: an app that knows how loads the timeframe and names the chart with
    /// [`Host::set_chart_timeframe`], in one undo group.
    SetTimeframe {
        /// The window the chart is in.
        window: WindowKey,
        /// The chart.
        chart: ChartId,
        /// The timeframe the shell asked for.
        timeframe: String,
    },
    /// The shell asked for a timeframe (`SetTimeframe`) that the chart can't change to. The shell's
    /// call was refused, and the app can tell the user why.
    TimeframeRefused {
        /// The window the chart is in.
        window: WindowKey,
        /// The chart.
        chart: ChartId,
        /// The timeframe the shell asked for.
        timeframe: String,
        /// Why the chart can't change to it.
        reason: TimeframeRefusal,
    },
    /// The shell ran one of the app's own commands (`RunCommand` with `plugin: None`). Run it in
    /// [`Host::without_input`], or the press that picked it could answer what the command asks.
    RunCommand {
        /// The window the command ran in.
        window: WindowKey,
        /// The command's id.
        command: String,
        /// The panel node the command targeted, for a node menu entry, or `None`.
        node: Option<NodeId>,
        /// The point on the chart from the host's last secondary-button press, for a chart-plot
        /// menu entry, or `None`.
        point: Option<ChartPoint>,
    },
    /// The shell asked to open the host's settings form for `node` (`OpenSettings`, ADR 0062).
    OpenSettings {
        /// The open window from which the user can reach `node`.
        window: WindowKey,
        /// The node whose settings the form edits.
        node: NodeId,
        /// The layer the form edits, verified to be in `node`'s stack.
        target: LayerTarget,
        /// Which fields the form shows: primary or full.
        view: View,
    },
    /// The shell asked to open the host's plugin manager (`PluginManager`).
    PluginManager,
    /// The user pressed Restore on the empty state of a chart that lacks plugin `plugin`
    /// ([`Host::missing_plugin`]), for the app to load it again (#693).
    RestorePlugin {
        /// The window the chart is in.
        window: WindowKey,
        /// The plugin's id.
        plugin: String,
    },
    /// The shell asked to open the host's install flow (`Install`), with no arguments.
    Install,
    /// The shell asked to open the host's command palette in `window` (`OpenPalette`, ADR 0075).
    ///
    /// Carries no text: the host owns the palette's query field. When `anchor` is `Some`, the
    /// box opens below it, clamped inside the window; when `None`, it opens centred at the top of
    /// the window.
    OpenPalette {
        /// The open window the palette opens in.
        window: WindowKey,
        /// The scope to open on, or `None` for every scope.
        scope: Option<Scope>,
        /// The anchor rectangle in the window's pixels, or `None` for top centre.
        anchor: Option<Rect>,
    },
    /// The user changed the shell setting from the plain window's `Shells` menu (ADR 0064).
    /// The host already swapped to this choice; the app saves it into [`Preferences`](crate::Preferences).
    ShellChanged(ShellChoice),
    /// A host-reserved chord (`Save`, `Settings`, `Panic` or `Inspect`) was pressed and
    /// intercepted before any shell saw it (ADR 0064). For `Inspect` the app calls
    /// [`Windows::inspect_focused`](crate::Windows::inspect_focused) and shows its card.
    Reserved {
        /// The window that received the key press.
        window: WindowKey,
        /// Which reserved action was triggered.
        action: ReservedAction,
    },
}

/// Why a chart didn't change to a timeframe the shell asked for
/// ([`ShellEffect::TimeframeRefused`]). A text it holds is that of the error, cut to 1024 bytes. It
/// is for a log: the user needs the app's own words, since it names nodes and settings, or is a
/// plugin's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimeframeRefusal {
    /// The source doesn't offer it ([`TimeframeOutcome::NotOffered`]). Nothing changed.
    NotOffered,
    /// The source offers it, but the chart can't change to it, as when a value for the chart's
    /// symbol overrides it, or when an indicator's plugin refuses its values for that timeframe.
    /// Nothing changed.
    NotLoaded(String),
    /// The chart can't change to it, and what had changed by then couldn't be taken back
    /// ([`EntryError::NotTakenBack`]). The source may load the new timeframe while the chart is
    /// still named by the old one.
    HalfMade(String),
}

impl TimeframeRefusal {
    pub(super) fn of(error: &WindowError) -> Self {
        let text = cut_error(error.to_string());
        let half_made = matches!(
            error,
            WindowError::Source(entry) if matches!(**entry, EntryError::NotTakenBack { .. })
        );
        if half_made {
            Self::HalfMade(text)
        } else {
            Self::NotLoaded(text)
        }
    }
}

/// Computes the command palette box rectangle in window pixels for `window_size`, preferred
/// `box_size` `(width, height)`, optional shell `anchor` from [`ShellEffect::OpenPalette`], and
/// outer `margin` (ADR 0075).
///
/// With a valid `anchor` (finite fields and non-negative size), the box opens below `anchor`;
/// otherwise it opens centred at the top of the window. In either case the box shrinks to fit
/// small windows and clamps whole inside `(0, 0, window_width, window_height)`.
#[must_use]
pub fn place_palette(
    window_size: PhysicalSize<u32>,
    box_size: (f32, f32),
    anchor: Option<Rect>,
    margin: f32,
) -> Rect {
    achart_palette::palette_rect(
        achart_palette::Placement {
            window_width: pixels(window_size.width),
            window_height: pixels(window_size.height),
            anchor: anchor.filter(|&rect| valid_anchor(rect)),
        },
        box_size.0,
        box_size.1,
        margin,
    )
}

/// Carries out one [`ShellCall`] against `windows` and `host`, enforcing the desktop host's
/// existence and reachability checks (ADR 0064).
pub(crate) fn act_shell_call(
    windows: &mut Windows,
    host: &mut Host,
    call: ShellCall<'_>,
) -> Result<ShellCallAnswer, HostError> {
    match call {
        ShellCall::OpenWindow => open_window_call(windows, host),
        ShellCall::CloseWindow(window) => close_window_call(windows, host, window),
        ShellCall::KeyboardTarget { window, target } => {
            keyboard_target_call(windows, host, window, target)
        }
        ShellCall::OpenPanel { window, plugin } => open_panel_call(windows, host, window, plugin),
        ShellCall::ClosePanel { node } => close_panel_call(windows, host, node),
        ShellCall::MovePanel { node, window } => move_panel_call(windows, host, node, window),
        ShellCall::SplitChart {
            chart,
            direction,
            place,
        } => split_chart_call(windows, host, chart, direction, place),
        ShellCall::RemoveChart(chart) => remove_chart_call(windows, host, chart),
        ShellCall::MoveChart { chart, window } => move_chart_call(windows, host, chart, window),
        ShellCall::SetSymbol { chart, symbol } => set_symbol_call(windows, host, chart, symbol),
        ShellCall::SetTimeframe { chart, timeframe } => {
            set_timeframe_call(windows, host, chart, timeframe)
        }
        ShellCall::SetLinkGroup { chart, group } => {
            set_link_group_call(windows, host, chart, group)
        }
        ShellCall::RunCommand {
            window,
            command,
            node,
        } => run_command_call(windows, host, window, command, node),
        ShellCall::OpenSettings {
            node,
            target,
            variant,
            view,
        } => open_settings_call(windows, host, node, (target, variant, view)),
        ShellCall::PluginManager => {
            windows.effects.push(ShellEffect::PluginManager);
            Ok(ShellCallAnswer::Done)
        }
        ShellCall::Install => {
            windows.effects.push(ShellEffect::Install);
            Ok(ShellCallAnswer::Done)
        }
        ShellCall::OpenPalette {
            window,
            scope,
            anchor,
        } => open_palette_call(windows, window, scope, anchor),
        ShellCall::SetActiveTool(tool) => host
            .set_active_tool(tool)
            .map(|()| ShellCallAnswer::Done)
            .map_err(|error| denied(error.to_string())),
        ShellCall::SetChartType { chart, kind } => set_chart_type_call(windows, host, chart, kind),
    }
}

fn open_palette_call(
    windows: &mut Windows,
    window: WindowId,
    scope: Option<Scope>,
    anchor: Option<Rect>,
) -> Result<ShellCallAnswer, HostError> {
    let key = existing_window(windows, window)?;
    if let Some(rect) = anchor
        && !valid_anchor(rect)
    {
        return Err(malformed(
            "an anchor must have finite fields and non-negative size".into(),
        ));
    }
    windows.effects.push(ShellEffect::OpenPalette {
        window: key,
        scope,
        anchor,
    });
    Ok(ShellCallAnswer::Done)
}

const fn valid_anchor(rect: Rect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width >= 0.0
        && rect.height >= 0.0
}

fn open_window_call(windows: &mut Windows, host: &mut Host) -> Result<ShellCallAnswer, HostError> {
    let (key, chart) = windows
        .open(host, empty_chart(windows, String::new(), String::new()))
        .map_err(|error| window_error(&error))?;
    windows
        .effects
        .push(ShellEffect::WindowOpened { window: key, chart });
    Ok(ShellCallAnswer::Window(WindowId(key.0)))
}

fn close_window_call(
    windows: &mut Windows,
    host: &mut Host,
    window: WindowId,
) -> Result<ShellCallAnswer, HostError> {
    let key = existing_window(windows, window)?;
    let panels = windows
        .window(key)
        .map_or_else(Vec::new, |window| window.panels().to_vec());
    // Built before the close, which removes the nodes that name each plugin.
    let closed: Vec<ShellEffect> = panels
        .into_iter()
        .filter_map(|node| panel_closed_effect(host, key, node))
        .collect();
    if windows.close(host, key) {
        windows.effects.extend(closed);
    }
    Ok(ShellCallAnswer::Done)
}

fn keyboard_target_call(
    windows: &mut Windows,
    host: &mut Host,
    window: WindowId,
    target: KeyboardTarget,
) -> Result<ShellCallAnswer, HostError> {
    let key = existing_window(windows, window)?;
    if let KeyboardTarget::Panel(number) = target {
        let (panel_window, _node) = find_panel(windows, host, number)?;
        if panel_window != key {
            return Err(denied(format!(
                "panel {number} isn't in window {}",
                window.0
            )));
        }
    }
    windows
        .set_keyboard_target(host, key, target)
        .map_err(|error| window_error(&error))?;
    Ok(ShellCallAnswer::Done)
}

fn open_panel_call(
    windows: &mut Windows,
    host: &mut Host,
    window: WindowId,
    plugin: &str,
) -> Result<ShellCallAnswer, HostError> {
    let key = existing_window(windows, window)?;
    let node = host
        .open_panel_resolved(plugin, window)
        .map_err(|error| match error {
            DesktopError::NotAPanel(_) | DesktopError::UnknownPlugin(_) => {
                denied(error.to_string())
            }
            DesktopError::Plugin(_)
            | DesktopError::Node(_)
            | DesktopError::NotANode(_)
            | DesktopError::NotAShell(_)
            | DesktopError::NotASeries(_)
            | DesktopError::NotATool(_)
            | DesktopError::AlreadyLoaded(_)
            | DesktopError::Compiling(_)
            | DesktopError::DeveloperTools(_)
            | DesktopError::Reload(_)
            | DesktopError::Migration(_)
            | DesktopError::Step(_)
            | DesktopError::Chart(_)
            | DesktopError::Renderer(_)
            | DesktopError::EventLoop(_)
            | DesktopError::Window(_)
            | DesktopError::Icon(_)
            | DesktopError::Preferences(_)
            | DesktopError::Invoke(_)
            | DesktopError::Exit { .. }
            | DesktopError::Settings(_)
            | DesktopError::Series(_) => failed(error.to_string()),
        })?;
    windows.follow_graph(host);
    windows.effects.push(ShellEffect::PanelOpened {
        window: key,
        node,
        plugin: plugin.to_owned(),
    });
    Ok(ShellCallAnswer::Node(node_number(node)))
}

fn close_panel_call(
    windows: &mut Windows,
    host: &mut Host,
    node: u64,
) -> Result<ShellCallAnswer, HostError> {
    let (key, node_id) = find_panel(windows, host, node)?;
    windows
        .close_panel_and_report(host, key, node_id)
        .map_err(|error| window_error(&error))?;
    Ok(ShellCallAnswer::Done)
}

fn move_panel_call(
    windows: &mut Windows,
    host: &mut Host,
    node: u64,
    window: WindowId,
) -> Result<ShellCallAnswer, HostError> {
    let to = existing_window(windows, window)?;
    let (_from, node_id) = find_panel(windows, host, node)?;
    windows
        .move_panel(host, node_id, to)
        .map_err(|error| window_error(&error))?;
    Ok(ShellCallAnswer::Done)
}

fn split_chart_call(
    windows: &mut Windows,
    host: &mut Host,
    chart: ChartId,
    direction: Direction,
    place: Place,
) -> Result<ShellCallAnswer, HostError> {
    let key = existing_chart_window(windows, chart)?;
    let (symbol, timeframe) = host
        .graph()
        .chart(chart)
        .map(|state| (state.symbol.clone(), state.timeframe.clone()))
        .unwrap_or_default();
    let beside = Beside {
        next_to: chart,
        direction,
        place,
    };
    let added = windows
        .split(host, key, beside, empty_chart(windows, symbol, timeframe))
        .map_err(|error| window_error(&error))?;
    windows.effects.push(ShellEffect::ChartSplit {
        window: key,
        chart: added,
        from: chart,
    });
    Ok(ShellCallAnswer::Chart(added))
}

fn remove_chart_call(
    windows: &mut Windows,
    host: &mut Host,
    chart: ChartId,
) -> Result<ShellCallAnswer, HostError> {
    let key = existing_chart_window(windows, chart)?;
    windows
        .close_chart(host, key, chart)
        .map_err(|error| window_error(&error))?;
    Ok(ShellCallAnswer::Done)
}

fn move_chart_call(
    windows: &mut Windows,
    host: &mut Host,
    chart: ChartId,
    window: WindowId,
) -> Result<ShellCallAnswer, HostError> {
    let to = existing_window(windows, window)?;
    let _from = existing_chart_window(windows, chart)?;
    let next_to = windows
        .window(to)
        .and_then(|target| target.layout())
        .and_then(|layout| layout.charts().first().map(|&(id, _)| id))
        .unwrap_or(ChartId(0));
    let beside = Beside {
        next_to,
        direction: Direction::LeftToRight,
        place: Place::After,
    };
    windows
        .move_chart(host, chart, to, beside)
        .map_err(|error| window_error(&error))?;
    Ok(ShellCallAnswer::Done)
}

fn set_symbol_call(
    windows: &mut Windows,
    host: &mut Host,
    chart: ChartId,
    symbol: &str,
) -> Result<ShellCallAnswer, HostError> {
    let key = existing_chart_window(windows, chart)?;
    let changed = windows
        .set_symbol(host, key, chart, symbol)
        .map_err(|error| window_error(&error))?;
    windows
        .effects
        .extend(changed.into_iter().map(ShellEffect::SymbolChanged));
    Ok(ShellCallAnswer::Done)
}

fn set_timeframe_call(
    windows: &mut Windows,
    host: &mut Host,
    chart: ChartId,
    timeframe: &str,
) -> Result<ShellCallAnswer, HostError> {
    let window = existing_chart_window(windows, chart)?;
    let refused = |reason| ShellEffect::TimeframeRefused {
        window,
        chart,
        timeframe: timeframe.to_owned(),
        reason,
    };
    let (effect, answer) = match windows.set_timeframe(host, window, chart, timeframe) {
        Ok(TimeframeOutcome::Unchanged) => return Ok(ShellCallAnswer::Done),
        Ok(TimeframeOutcome::Loaded { old, opened }) => {
            let changed = ShellEffect::TimeframeChanged {
                window,
                chart,
                old,
                opened,
            };
            (changed, Ok(ShellCallAnswer::Done))
        }
        Ok(TimeframeOutcome::LeftToApp) => {
            let left = ShellEffect::SetTimeframe {
                window,
                chart,
                timeframe: timeframe.to_owned(),
            };
            (left, Ok(ShellCallAnswer::Done))
        }
        Ok(TimeframeOutcome::NotOffered) => {
            let error = malformed(format!("the source of {chart} doesn't offer {timeframe}"));
            (refused(TimeframeRefusal::NotOffered), Err(error))
        }
        Err(error) => (
            refused(TimeframeRefusal::of(&error)),
            Err(window_error(&error)),
        ),
    };
    windows.effects.push(effect);
    answer
}

/// Sets a chart's type, and then makes the chart-type commands mark it: the shell acted on this
/// chart, so it is the one the user works in. A refused call changes neither.
fn set_chart_type_call(
    windows: &Windows,
    host: &mut Host,
    chart: ChartId,
    kind: &str,
) -> Result<ShellCallAnswer, HostError> {
    existing_chart_window(windows, chart)?;
    host.set_chart_type(chart, kind)
        .map_err(|error| chart_type_error(&error))?;
    host.set_command_chart(Some(chart));
    Ok(ShellCallAnswer::Done)
}

fn set_link_group_call(
    windows: &mut Windows,
    host: &mut Host,
    chart: ChartId,
    group: Option<achart_view::LinkGroup>,
) -> Result<ShellCallAnswer, HostError> {
    let key = existing_chart_window(windows, chart)?;
    windows
        .set_link_group(host, key, chart, group)
        .map_err(|error| window_error(&error))?;
    Ok(ShellCallAnswer::Done)
}

fn run_command_call(
    windows: &mut Windows,
    host: &mut Host,
    window: WindowId,
    command: CommandName<'_>,
    node: Option<u64>,
) -> Result<ShellCallAnswer, HostError> {
    let key = existing_window(windows, window)?;
    let target_node = match node {
        Some(number) => Some(panel_for_command(windows, host, number, command.plugin)?),
        None => None,
    };
    let menus = command_menus(host, command);
    let point = if target_node.is_none() && menus.contains(&MenuContext::Chart) {
        windows.context_chart_point(host, key)
    } else {
        None
    };
    dispatch_command(windows, host, key, command, (target_node, point))?;
    Ok(ShellCallAnswer::Done)
}

fn panel_for_command(
    windows: &Windows,
    host: &Host,
    number: u64,
    plugin: Option<&str>,
) -> Result<NodeId, HostError> {
    let (_panel_window, node_id) = find_panel(windows, host, number)?;
    if let Some(plugin) = plugin
        && host
            .graph()
            .description(node_id)
            .is_none_or(|description| description.kind != plugin)
    {
        return Err(denied(format!("panel {number} isn't a node of {plugin}")));
    }
    Ok(node_id)
}

fn dispatch_command(
    windows: &mut Windows,
    host: &mut Host,
    key: WindowKey,
    command: CommandName<'_>,
    (target_node, point): (Option<NodeId>, Option<ChartPoint>),
) -> Result<(), HostError> {
    match command.plugin {
        None => {
            windows.effects.push(ShellEffect::RunCommand {
                window: key,
                command: command.id.to_owned(),
                node: target_node,
                point,
            });
            Ok(())
        }
        Some(plugin) if host.shell() == Some(plugin) => {
            run_shell_own_command(windows, host, key, command.id, target_node)
        }
        Some(plugin) => {
            let invocation = Invocation {
                command: command.id.to_owned(),
                point,
                arguments: None,
            };
            // The host denies the shell's calls during a developer tool's command (ADR 0074), and
            // the desktop runs the shell's commands only for the user, so this call is theirs.
            let invoked = match target_node {
                Some(node_id) => {
                    let link = host
                        .node_link(node_id)
                        .ok_or_else(|| failed(format!("{node_id} has no live link")))?;
                    host.bus()
                        .invoke_node(plugin, link, &invocation, InvokedBy::User)
                }
                None => host.bus().invoke(plugin, &invocation, InvokedBy::User),
            };
            invoked.map_err(|error| failed(error.to_string()))
        }
    }
}

fn run_shell_own_command(
    windows: &mut Windows,
    host: &mut Host,
    key: WindowKey,
    id: &str,
    target_node: Option<NodeId>,
) -> Result<(), HostError> {
    if target_node.is_some() {
        return Err(denied("the shell has no node".into()));
    }
    if host.shell_in_command() {
        return Err(failed("the shell is already running a command".into()));
    }
    if host.shell_busy() {
        let queued = host.queue_shell_command(ShellCommand {
            command: id.to_owned(),
            window: WindowId(key.0),
        });
        if !queued {
            return Err(denied(
                "the shell may run at most one of its own commands per Input".into(),
            ));
        }
    } else {
        let _redraw = windows.shell_command(host, key, id);
    }
    Ok(())
}

fn open_settings_call(
    windows: &mut Windows,
    host: &Host,
    node: u64,
    (target, variant, view): (SettingsTarget, SettingsVariant, FormView),
) -> Result<ShellCallAnswer, HostError> {
    let node_id = existing_node(host, node)?;
    let (window, chart) = reachable_owner(windows, host, node_id)?;
    let plugin = host
        .graph()
        .description(node_id)
        .map(|description| description.kind.clone())
        .ok_or_else(|| malformed(format!("no node {node} exists")))?;
    let scope = settings_scope(host, node_id, window, chart, target)?;
    let variant = settings_variant(host, chart, variant)?;
    let layer = LayerTarget {
        plugin,
        scope,
        variant,
    };
    let form_view = match view {
        FormView::Primary => View::Primary,
        FormView::Full => View::Full,
    };
    host.settings_form(Subject::Node(node_id), &layer, form_view, None)
        .map_err(|error| stack_error(&error))?;
    windows.effects.push(ShellEffect::OpenSettings {
        window,
        node: node_id,
        target: layer,
        view: form_view,
    });
    Ok(ShellCallAnswer::Done)
}

/// The open window (and owning chart, if any) from which the user can reach `node`.
/// Refuses nodes with no owner or whose owning window or chart isn't in an open window.
fn reachable_owner(
    windows: &Windows,
    host: &Host,
    node: NodeId,
) -> Result<(WindowKey, Option<ChartId>), HostError> {
    match host.graph().owner(node) {
        // A panel's source is reached where the panel is, but no chart's rules reach it.
        Some(Owner::Node(owner)) => {
            reachable_owner(windows, host, owner).map(|(window, _)| (window, None))
        }
        Some(Owner::Window(id)) => {
            let key = WindowKey(id.0);
            if windows.open.contains_key(&key) {
                Ok((key, None))
            } else {
                Err(denied(format!("{node}'s window isn't open")))
            }
        }
        Some(Owner::Chart(chart)) => windows
            .chart_window(chart)
            .map(|key| (key, Some(chart)))
            .ok_or_else(|| denied(format!("{node}'s chart isn't in an open window"))),
        None => Err(denied(format!("{node} isn't reachable from a window"))),
    }
}

fn settings_scope(
    host: &Host,
    node: NodeId,
    window: WindowKey,
    chart: Option<ChartId>,
    target: SettingsTarget,
) -> Result<TargetScope, HostError> {
    match target {
        SettingsTarget::Node => Ok(TargetScope::Node(node)),
        SettingsTarget::Chart => chart
            .map(TargetScope::Chart)
            .ok_or_else(|| malformed(format!("{node} isn't owned by a chart"))),
        SettingsTarget::Window => Ok(TargetScope::Window(WindowId(window.0))),
        SettingsTarget::Workspace => Ok(TargetScope::Workspace),
        SettingsTarget::Defaults => Ok(TargetScope::Defaults),
        SettingsTarget::Preset => host
            .followed_preset(node)
            .map(|id| TargetScope::Preset(node, Box::new(id)))
            .ok_or_else(|| failed(format!("{node} follows no preset"))),
    }
}

fn settings_variant(
    host: &Host,
    chart: Option<ChartId>,
    variant: SettingsVariant,
) -> Result<Variant, HostError> {
    let chart_state = || {
        chart
            .and_then(|id| host.graph().chart(id))
            .ok_or_else(|| malformed("symbol and timeframe variants need a chart".into()))
    };
    match variant {
        SettingsVariant::All => Ok(Variant::All),
        SettingsVariant::Symbol => {
            let symbol = &chart_state()?.symbol;
            if symbol.is_empty() {
                return Err(malformed("the chart has no symbol".into()));
            }
            Ok(Variant::Symbol(symbol.clone()))
        }
        SettingsVariant::Timeframe => {
            let timeframe = &chart_state()?.timeframe;
            if timeframe.is_empty() {
                return Err(malformed("the chart has no timeframe".into()));
            }
            Ok(Variant::Timeframe(timeframe.clone()))
        }
        SettingsVariant::SymbolAndTimeframe => {
            let state = chart_state()?;
            if state.symbol.is_empty() || state.timeframe.is_empty() {
                return Err(malformed(
                    "the chart needs both a symbol and a timeframe".into(),
                ));
            }
            Ok(Variant::Both {
                symbol: state.symbol.clone(),
                timeframe: state.timeframe.clone(),
            })
        }
    }
}

/// The context menus `command` appears in, from the last `Installed` sent to the shell or the
/// bus's registered plugin commands.
fn command_menus(host: &Host, command: CommandName<'_>) -> Vec<MenuContext> {
    if let Some(installed) = host.shell_installed_snapshot()
        && let Some(listed) = installed
            .commands
            .iter()
            .find(|listed| listed.plugin.as_deref() == command.plugin && listed.id == command.id)
    {
        return listed.menus.clone();
    }
    let Some(plugin) = command.plugin else {
        return Vec::new();
    };
    host.bus()
        .commands()
        .into_iter()
        .find(|offered| offered.plugin == plugin)
        .map(|offered| {
            offered
                .commands
                .menu
                .iter()
                .filter(|entry| entry.command == command.id)
                .map(|entry| entry.context)
                .collect()
        })
        .unwrap_or_default()
}

fn empty_chart(windows: &Windows, symbol: String, timeframe: String) -> NewChart {
    NewChart {
        view: ChartView::new(),
        chart: Chart {
            range: windows.starting_range,
            panes: windows.new_chart_panes.clone(),
            link: None,
        },
        symbol,
        timeframe,
    }
}

fn existing_window(windows: &Windows, window: WindowId) -> Result<WindowKey, HostError> {
    let key = WindowKey(window.0);
    windows
        .open
        .contains_key(&key)
        .then_some(key)
        .ok_or_else(|| malformed(format!("no window {} is open", window.0)))
}

fn existing_chart_window(windows: &Windows, chart: ChartId) -> Result<WindowKey, HostError> {
    windows
        .chart_window(chart)
        .ok_or_else(|| malformed(format!("no chart {} is open", chart.0)))
}

fn existing_node(host: &Host, number: u64) -> Result<NodeId, HostError> {
    usize::try_from(number)
        .ok()
        .map(NodeId::from_index)
        .filter(|&node| host.graph().description(node).is_some())
        .ok_or_else(|| malformed(format!("no node {number} exists")))
}

fn find_panel(
    windows: &Windows,
    host: &Host,
    number: u64,
) -> Result<(WindowKey, NodeId), HostError> {
    let node = existing_node(host, number)?;
    if !host.is_panel(node) {
        return Err(denied(format!("node {number} isn't a panel")));
    }
    let key = windows
        .panel_window(node)
        .ok_or_else(|| denied(format!("panel {number} isn't in an open window")))?;
    Ok((key, node))
}

fn window_error(error: &WindowError) -> HostError {
    match error {
        WindowError::NoSuchWindow(_)
        | WindowError::SameWindow(_)
        | WindowError::Layout(_)
        | WindowError::NoSuchPanel(_) => malformed(error.to_string()),
        WindowError::Saved(_)
        | WindowError::Edit(_)
        | WindowError::Source(_)
        | WindowError::Unwritable(_) => failed(error.to_string()),
    }
}

fn chart_type_error(error: &ChartTypeError) -> HostError {
    match error {
        ChartTypeError::NoSuchChart(_)
        | ChartTypeError::NoPriceSeries(_)
        | ChartTypeError::UnknownKind(_)
        | ChartTypeError::NotAChartType(_)
        | ChartTypeError::Unfit { .. } => malformed(error.to_string()),
        ChartTypeError::Stack(error) => stack_error(error),
    }
}

fn stack_error(error: &StackError) -> HostError {
    match error {
        StackError::NoSuchSubject(_)
        | StackError::NoSchema(_)
        | StackError::WrongPlugin(_)
        | StackError::NotInStack(_) => malformed(error.to_string()),
        StackError::TooLarge { .. }
        | StackError::Unencodable
        | StackError::Unwritable(_)
        | StackError::Overridden { .. }
        | StackError::Layer(_)
        | StackError::Chart(_)
        | StackError::Owner(_)
        | StackError::Build { .. }
        | StackError::Replace(_)
        | StackError::Series(_) => failed(error.to_string()),
    }
}

const fn denied(message: String) -> HostError {
    HostError {
        kind: ErrorKind::Denied,
        message,
    }
}

const fn malformed(message: String) -> HostError {
    HostError {
        kind: ErrorKind::Malformed,
        message,
    }
}

const fn failed(message: String) -> HostError {
    HostError {
        kind: ErrorKind::Failed,
        message,
    }
}
