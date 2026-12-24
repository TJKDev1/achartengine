//! The host calls only the shell makes, 17 to 33, 36 and 39 (ADR 0064, ADR 0075, ADR 0065's
//! amendment for #688).

use achart_core::{ChartId, WindowId};
use achart_draw::Rect;
use achart_view::{Direction, LinkGroup, Place};

use super::{
    KeyboardTarget, read_chart, read_command_id, read_keyboard_target, read_node, read_plugin_id,
    read_window, write_keyboard_target,
};
use crate::DecodeError;
use crate::palette::Scope;
use crate::read::{Reader, malformed};
use crate::tool::{read_rect, write_rect};
use crate::write::Writer;

// The tags of `ShellCall`'s variants, in the order of ADR 0064's table.
pub(crate) const OPEN_WINDOW: u64 = 17;
const CLOSE_WINDOW: u64 = 18;
const KEYBOARD_TARGET: u64 = 19;
const OPEN_PANEL: u64 = 20;
const CLOSE_PANEL: u64 = 21;
const MOVE_PANEL: u64 = 22;
const SPLIT_CHART: u64 = 23;
const REMOVE_CHART: u64 = 24;
const MOVE_CHART: u64 = 25;
const SET_SYMBOL: u64 = 26;
const SET_TIMEFRAME: u64 = 27;
const SET_LINK_GROUP: u64 = 28;
const RUN_COMMAND: u64 = 29;
const OPEN_SETTINGS: u64 = 30;
const PLUGIN_MANAGER: u64 = 31;
const INSTALL: u64 = 32;
pub(crate) const OPEN_PALETTE: u64 = 33;
// 34 and 35 are the command state and the clipboard write (ADR 0078, ADR 0009), which other
// roles make, so the shell's numbering skips them.
pub(crate) const SET_CHART_TYPE: u64 = 36;
pub(crate) const SET_ACTIVE_TOOL: u64 = 39;

const EXPECTED_TAG: &str = "a shell call's tag: 17 to 33, 36 or 39";

/// The most bytes a symbol in [`ShellCall::SetSymbol`] may take; a longer one doesn't decode.
///
/// Exchange symbols, futures and option codes such as `SPY 251219C00650000` take under 32 bytes.
/// The cap leaves room for a long prefix, and keeps a shell from sending a networked source a
/// whole screen of what it shows, packed into one symbol (ADR 0064's amendment).
pub const MAX_SYMBOL_BYTES: usize = 64;

/// The most bytes a timeframe in [`ShellCall::SetTimeframe`] may take; a longer one doesn't
/// decode. A timeframe such as `15m` or `1D` takes a few bytes, and the cap bounds what it can
/// carry to a source as [`MAX_SYMBOL_BYTES`] does.
pub const MAX_TIMEFRAME_BYTES: usize = 16;

/// A call the shell makes to change the app for the user, which crosses as one of
/// [`HostRequest::Shell`](crate::HostRequest::Shell)'s tags, 17 to 33, 36 and 39.
///
/// The host allows the calls only while the shell handles an Input that
/// [`acts`](super::ShellInput::acts) or one of its commands, and answers each at once with
/// [`HostResponse::Value`](crate::HostResponse::Value): the value [`ShellCall::answer`] names.
/// Nothing a call does skips a trust screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShellCall<'a> {
    /// Opens a window, answered with its [`WindowId`].
    OpenWindow,
    /// Closes a window, with its charts and panels.
    CloseWindow(WindowId),
    /// Sets what has a window's keyboard.
    KeyboardTarget {
        /// The window.
        window: WindowId,
        /// What gets its keys.
        target: KeyboardTarget,
    },
    /// Opens a panel of an installed plugin in a window, adding its node, answered with the
    /// node's number.
    OpenPanel {
        /// The window.
        window: WindowId,
        /// The plugin's id.
        plugin: &'a str,
    },
    /// Closes a panel, removing its node.
    ClosePanel {
        /// The panel's node.
        node: u64,
    },
    /// Moves a panel to another window.
    MovePanel {
        /// The panel's node.
        node: u64,
        /// The window it goes to.
        window: WindowId,
    },
    /// Splits a chart, putting a new chart beside it, answered with the new chart's id.
    SplitChart {
        /// The chart to split.
        chart: ChartId,
        /// Side by side or one above the other.
        direction: Direction,
        /// Whether the new chart goes before the chart or after it.
        place: Place,
    },
    /// Removes a chart from its layout.
    RemoveChart(ChartId),
    /// Moves a chart to another window (ADR 0058).
    MoveChart {
        /// The chart.
        chart: ChartId,
        /// The window it goes to.
        window: WindowId,
    },
    /// Sets a chart's symbol, and its link group's.
    SetSymbol {
        /// The chart.
        chart: ChartId,
        /// The symbol, 1 to [`MAX_SYMBOL_BYTES`] bytes.
        symbol: &'a str,
    },
    /// Loads a chart's source in another timeframe and names the chart by it, in one undo step.
    /// The host refuses a timeframe that isn't among the
    /// [`timeframes`](super::ChartSource::timeframes) of the chart's source. If the source lists
    /// none, the host changes nothing and leaves the call to the app.
    SetTimeframe {
        /// The chart.
        chart: ChartId,
        /// The timeframe, such as `1h`, 1 to [`MAX_TIMEFRAME_BYTES`] bytes.
        timeframe: &'a str,
    },
    /// Puts a chart in a link group, or in none.
    SetLinkGroup {
        /// The chart.
        chart: ChartId,
        /// The group, or `None`.
        group: Option<LinkGroup>,
    },
    /// Runs a command as if the user had pressed its chord in a window. A chart-plot entry's
    /// time and price come from the host's last secondary-button press on a chart.
    RunCommand {
        /// The window.
        window: WindowId,
        /// The command.
        command: CommandName<'a>,
        /// The node, for a node's menu entry, or `None`.
        node: Option<u64>,
    },
    /// Opens the host's settings form for a node's settings (ADR 0062).
    OpenSettings {
        /// The node whose settings the form shows.
        node: u64,
        /// The layer the form edits.
        target: SettingsTarget,
        /// Whether the layer is for every symbol and timeframe or for the chart's.
        variant: SettingsVariant,
        /// Which fields the form shows.
        view: FormView,
    },
    /// Opens the plugin manager.
    PluginManager,
    /// Opens the install flow.
    Install,
    /// Opens the host's command palette in a window (ADR 0075).
    ///
    /// Carries no text, so a shell can't put words into the box for a plugin to receive. With
    /// `anchor`, the box opens below it, clamped whole inside the window; without one, at the
    /// top centre.
    OpenPalette {
        /// The window the palette opens in.
        window: WindowId,
        /// The scope to open on, or `None` for every scope.
        scope: Option<Scope>,
        /// A rectangle in the window's pixels (finite fields and non-negative size) that the
        /// box opens below, or `None` for the top centre.
        anchor: Option<Rect>,
    },
    /// Draws a chart's main series with another kind of series, such as `chart.line` in place
    /// of `chart.candles`, keeping what it reads (ADR 0065's amendment for #688).
    SetChartType {
        /// The chart.
        chart: ChartId,
        /// The kind of series, a plugin id such as `chart.line`, which must be one of the
        /// app's chart types.
        kind: &'a str,
    },
    /// Selects a drawing tool by plugin id from Installed, or clears the selection with None.
    SetActiveTool(Option<&'a str>),
}

/// A command, by who offers it and its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandName<'a> {
    /// The plugin that offers it, or `None` for the app's own.
    pub plugin: Option<&'a str>,
    /// The command's id.
    pub id: &'a str,
}

/// The layer of a node's settings a form edits (ADR 0062).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTarget {
    /// The node's own values.
    Node,
    /// The values of its chart for every node of its plugin.
    Chart,
    /// The values of its window for every node of its plugin.
    Window,
    /// The workspace's values for every node of its plugin.
    Workspace,
    /// The user's defaults for its plugin.
    Defaults,
    /// The preset the node follows.
    Preset,
}

/// Whether a settings layer is for every symbol and timeframe or for the chart's current ones
/// (ADR 0062's variants).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsVariant {
    /// Every symbol and timeframe.
    All,
    /// The chart's symbol.
    Symbol,
    /// The chart's timeframe.
    Timeframe,
    /// The chart's symbol and timeframe together.
    SymbolAndTimeframe,
}

/// Which fields a settings form shows (ADR 0062).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormView {
    /// The primary fields only.
    Primary,
    /// Every field.
    Full,
}

/// What the host's answer to a [`ShellCall`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellCallAnswer {
    /// Nothing, `()`.
    Done,
    /// The window it opened.
    Window(WindowId),
    /// The node of the panel it opened.
    Node(u64),
    /// The chart it added.
    Chart(ChartId),
}

impl ShellCall<'_> {
    /// Which kind of [`ShellCallAnswer`] the call gets: a window for
    /// [`OpenWindow`](Self::OpenWindow), a node for [`OpenPanel`](Self::OpenPanel), a chart
    /// for [`SplitChart`](Self::SplitChart), and [`ShellCallAnswer::Done`] for the others.
    /// The ids in it are placeholders.
    #[must_use]
    pub const fn answer(&self) -> ShellCallAnswer {
        match self {
            Self::OpenWindow => ShellCallAnswer::Window(WindowId(0)),
            Self::OpenPanel { .. } => ShellCallAnswer::Node(0),
            Self::SplitChart { .. } => ShellCallAnswer::Chart(ChartId(0)),
            Self::CloseWindow(_)
            | Self::KeyboardTarget { .. }
            | Self::ClosePanel { .. }
            | Self::MovePanel { .. }
            | Self::RemoveChart(_)
            | Self::MoveChart { .. }
            | Self::SetSymbol { .. }
            | Self::SetTimeframe { .. }
            | Self::SetLinkGroup { .. }
            | Self::RunCommand { .. }
            | Self::OpenSettings { .. }
            | Self::PluginManager
            | Self::Install
            | Self::OpenPalette { .. }
            | Self::SetChartType { .. }
            | Self::SetActiveTool(_) => ShellCallAnswer::Done,
        }
    }

    /// Writes the call, its tag and fields in an array.
    #[expect(clippy::too_many_lines, reason = "one short arm per kind of call")]
    pub(crate) fn write(&self, writer: &mut Writer) {
        match *self {
            Self::OpenWindow => bare(writer, OPEN_WINDOW),
            Self::CloseWindow(window) => {
                writer.array(2);
                writer.uint(CLOSE_WINDOW);
                writer.uint(window.0);
            }
            Self::KeyboardTarget { window, target } => {
                writer.array(3);
                writer.uint(KEYBOARD_TARGET);
                writer.uint(window.0);
                write_keyboard_target(writer, target);
            }
            Self::OpenPanel { window, plugin } => {
                writer.array(3);
                writer.uint(OPEN_PANEL);
                writer.uint(window.0);
                writer.str(plugin);
            }
            Self::ClosePanel { node } => {
                writer.array(2);
                writer.uint(CLOSE_PANEL);
                writer.uint(node);
            }
            Self::MovePanel { node, window } => {
                writer.array(3);
                writer.uint(MOVE_PANEL);
                writer.uint(node);
                writer.uint(window.0);
            }
            Self::SplitChart {
                chart,
                direction,
                place,
            } => {
                writer.array(4);
                writer.uint(SPLIT_CHART);
                writer.uint(chart.0);
                writer.uint(direction_tag(direction));
                writer.uint(place_tag(place));
            }
            Self::RemoveChart(chart) => {
                writer.array(2);
                writer.uint(REMOVE_CHART);
                writer.uint(chart.0);
            }
            Self::MoveChart { chart, window } => {
                writer.array(3);
                writer.uint(MOVE_CHART);
                writer.uint(chart.0);
                writer.uint(window.0);
            }
            Self::SetSymbol { chart, symbol } => chart_str(writer, SET_SYMBOL, chart, symbol),
            Self::SetTimeframe { chart, timeframe } => {
                chart_str(writer, SET_TIMEFRAME, chart, timeframe);
            }
            Self::SetLinkGroup { chart, group } => {
                writer.array(3);
                writer.uint(SET_LINK_GROUP);
                writer.uint(chart.0);
                match group {
                    Some(group) => writer.uint(group.0),
                    None => writer.nil(),
                }
            }
            Self::RunCommand {
                window,
                command,
                node,
            } => write_run_command(writer, window, command, node),
            Self::OpenSettings {
                node,
                target,
                variant,
                view,
            } => {
                writer.array(5);
                writer.uint(OPEN_SETTINGS);
                writer.uint(node);
                writer.uint(target_tag(target));
                writer.uint(variant_tag(variant));
                writer.uint(view_tag(view));
            }
            Self::PluginManager => bare(writer, PLUGIN_MANAGER),
            Self::Install => bare(writer, INSTALL),
            Self::OpenPalette {
                window,
                scope,
                anchor,
            } => write_open_palette(writer, window, scope, anchor),
            Self::SetActiveTool(tool) => {
                writer.array(2);
                writer.uint(SET_ACTIVE_TOOL);
                match tool {
                    Some(plugin) => writer.str(plugin),
                    None => writer.nil(),
                }
            }
            Self::SetChartType { chart, kind } => chart_str(writer, SET_CHART_TYPE, chart, kind),
        }
    }

    /// Reads the call with tag `tag`, 17 to 33, 36 or 39, and `fields` fields, after its tag.
    #[expect(clippy::too_many_lines, reason = "one short arm per kind of call")]
    pub(crate) fn read<'a>(
        reader: &mut Reader<'a>,
        tag: u64,
        fields: usize,
    ) -> Result<ShellCall<'a>, DecodeError> {
        let expected_fields = match tag {
            OPEN_WINDOW | PLUGIN_MANAGER | INSTALL => 1,
            CLOSE_WINDOW | CLOSE_PANEL | REMOVE_CHART | SET_ACTIVE_TOOL => 2,
            KEYBOARD_TARGET | OPEN_PANEL | MOVE_PANEL | MOVE_CHART | SET_SYMBOL | SET_TIMEFRAME
            | SET_LINK_GROUP | SET_CHART_TYPE => 3,
            SPLIT_CHART | RUN_COMMAND | OPEN_PALETTE => 4,
            OPEN_SETTINGS => 5,
            _ => return Err(malformed(EXPECTED_TAG, 0)),
        };
        if fields != expected_fields {
            return Err(malformed(
                "a shell call: an array of its tag and fields, as ADR 0064's table gives them",
                0,
            ));
        }
        Ok(match tag {
            OPEN_WINDOW => ShellCall::OpenWindow,
            CLOSE_WINDOW => ShellCall::CloseWindow(read_window(reader)?),
            KEYBOARD_TARGET => ShellCall::KeyboardTarget {
                window: read_window(reader)?,
                target: read_keyboard_target(reader)?,
            },
            OPEN_PANEL => ShellCall::OpenPanel {
                window: read_window(reader)?,
                plugin: read_plugin_id(reader)?,
            },
            CLOSE_PANEL => ShellCall::ClosePanel {
                node: read_node(reader)?,
            },
            MOVE_PANEL => ShellCall::MovePanel {
                node: read_node(reader)?,
                window: read_window(reader)?,
            },
            SPLIT_CHART => ShellCall::SplitChart {
                chart: read_chart(reader)?,
                direction: read_tagged(reader, DIRECTIONS, direction_tag, EXPECTED_DIRECTION)?,
                place: read_tagged(reader, PLACES, place_tag, EXPECTED_PLACE)?,
            },
            REMOVE_CHART => ShellCall::RemoveChart(read_chart(reader)?),
            MOVE_CHART => ShellCall::MoveChart {
                chart: read_chart(reader)?,
                window: read_window(reader)?,
            },
            SET_SYMBOL => ShellCall::SetSymbol {
                chart: read_chart(reader)?,
                symbol: read_filled(reader, MAX_SYMBOL_BYTES, "a symbol: a str of 1 to 64 bytes")?,
            },
            SET_TIMEFRAME => ShellCall::SetTimeframe {
                chart: read_chart(reader)?,
                timeframe: read_filled(
                    reader,
                    MAX_TIMEFRAME_BYTES,
                    "a timeframe: a str of 1 to 16 bytes",
                )?,
            },
            SET_LINK_GROUP => ShellCall::SetLinkGroup {
                chart: read_chart(reader)?,
                group: if reader.nil() {
                    None
                } else {
                    Some(LinkGroup(reader.uint("a link group: an integer or nil")?))
                },
            },
            RUN_COMMAND => read_run_command(reader)?,
            OPEN_SETTINGS => read_open_settings(reader)?,
            PLUGIN_MANAGER => ShellCall::PluginManager,
            INSTALL => ShellCall::Install,
            OPEN_PALETTE => read_open_palette(reader)?,
            SET_ACTIVE_TOOL => ShellCall::SetActiveTool(if reader.nil() {
                None
            } else {
                Some(read_plugin_id(reader)?)
            }),
            SET_CHART_TYPE => ShellCall::SetChartType {
                chart: read_chart(reader)?,
                kind: read_plugin_id(reader)?,
            },
            _ => return Err(malformed(EXPECTED_TAG, 0)),
        })
    }
}

/// Whether `tag` is one of the shell's calls.
pub(crate) const fn is_shell_call(tag: u64) -> bool {
    (OPEN_WINDOW <= tag && tag <= OPEN_PALETTE) || matches!(tag, SET_CHART_TYPE | SET_ACTIVE_TOOL)
}

fn bare(writer: &mut Writer, tag: u64) {
    writer.array(1);
    writer.uint(tag);
}

fn chart_str(writer: &mut Writer, tag: u64, chart: ChartId, value: &str) {
    writer.array(3);
    writer.uint(tag);
    writer.uint(chart.0);
    writer.str(value);
}

/// Reads a str that isn't empty and takes at most `max` bytes.
fn read_filled<'a>(
    reader: &mut Reader<'a>,
    max: usize,
    expected: &'static str,
) -> Result<&'a str, DecodeError> {
    let at = reader.at();
    let value = reader.str(expected)?;
    if value.is_empty() || value.len() > max {
        return Err(malformed(expected, at));
    }
    Ok(value)
}

fn write_run_command(
    writer: &mut Writer,
    window: WindowId,
    command: CommandName<'_>,
    node: Option<u64>,
) {
    writer.array(4);
    writer.uint(RUN_COMMAND);
    writer.uint(window.0);
    writer.array(2);
    match command.plugin {
        Some(plugin) => writer.str(plugin),
        None => writer.nil(),
    }
    writer.str(command.id);
    match node {
        Some(node) => writer.uint(node),
        None => writer.nil(),
    }
}

fn read_run_command<'a>(reader: &mut Reader<'a>) -> Result<ShellCall<'a>, DecodeError> {
    let window = read_window(reader)?;
    reader.fields(2, "a command: [plugin: str or nil, id: str]")?;
    let plugin = if reader.nil() {
        None
    } else {
        Some(read_plugin_id(reader)?)
    };
    let id = read_command_id(reader)?;
    let node = if reader.nil() {
        None
    } else {
        Some(read_node(reader)?)
    };
    Ok(ShellCall::RunCommand {
        window,
        command: CommandName { plugin, id },
        node,
    })
}

fn read_open_settings<'a>(reader: &mut Reader<'a>) -> Result<ShellCall<'a>, DecodeError> {
    Ok(ShellCall::OpenSettings {
        node: read_node(reader)?,
        target: read_tagged(reader, TARGETS, target_tag, EXPECTED_TARGET)?,
        variant: read_tagged(reader, VARIANTS, variant_tag, EXPECTED_VARIANT)?,
        view: read_tagged(reader, VIEWS, view_tag, EXPECTED_VIEW)?,
    })
}

fn write_open_palette(
    writer: &mut Writer,
    window: WindowId,
    scope: Option<Scope>,
    anchor: Option<Rect>,
) {
    writer.array(4);
    writer.uint(OPEN_PALETTE);
    writer.uint(window.0);
    match scope {
        Some(scope) => writer.uint(scope.code().into()),
        None => writer.nil(),
    }
    match anchor {
        Some(anchor) => write_rect(writer, anchor),
        None => writer.nil(),
    }
}

fn read_open_palette<'a>(reader: &mut Reader<'a>) -> Result<ShellCall<'a>, DecodeError> {
    let window = read_window(reader)?;
    let scope = if reader.nil() {
        None
    } else {
        Some(Scope::read(reader)?)
    };
    let anchor = if reader.nil() {
        None
    } else {
        Some(read_anchor(reader)?)
    };
    Ok(ShellCall::OpenPalette {
        window,
        scope,
        anchor,
    })
}

pub(crate) fn read_anchor(reader: &mut Reader<'_>) -> Result<Rect, DecodeError> {
    const EXPECTED: &str =
        "an anchor: nil or [x, y, width, height] with finite fields and non-negative size";
    let at = reader.at();
    let rect = read_rect(reader)?;
    if !valid_anchor(rect) {
        return Err(malformed(EXPECTED, at));
    }
    Ok(rect)
}

const fn valid_anchor(rect: Rect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width >= 0.0
        && rect.height >= 0.0
}

/// Reads a number and finds the value of `all` whose tag it is.
fn read_tagged<T: Copy>(
    reader: &mut Reader<'_>,
    all: &[T],
    tag: fn(T) -> u64,
    expected: &'static str,
) -> Result<T, DecodeError> {
    let at = reader.at();
    let number = reader.uint(expected)?;
    all.iter()
        .copied()
        .find(|&value| tag(value) == number)
        .ok_or(malformed(expected, at))
}

const EXPECTED_DIRECTION: &str = "a direction: 0 side by side or 1 one above the other";
const DIRECTIONS: &[Direction] = &[Direction::LeftToRight, Direction::TopToBottom];

const fn direction_tag(direction: Direction) -> u64 {
    match direction {
        Direction::LeftToRight => 0,
        Direction::TopToBottom => 1,
    }
}

const EXPECTED_PLACE: &str = "a place: 0 before the chart or 1 after it";
const PLACES: &[Place] = &[Place::Before, Place::After];

const fn place_tag(place: Place) -> u64 {
    match place {
        Place::Before => 0,
        Place::After => 1,
    }
}

const EXPECTED_TARGET: &str =
    "a settings target: 0 node, 1 chart, 2 window, 3 workspace, 4 defaults or 5 preset";
const TARGETS: &[SettingsTarget] = &[
    SettingsTarget::Node,
    SettingsTarget::Chart,
    SettingsTarget::Window,
    SettingsTarget::Workspace,
    SettingsTarget::Defaults,
    SettingsTarget::Preset,
];

const fn target_tag(target: SettingsTarget) -> u64 {
    match target {
        SettingsTarget::Node => 0,
        SettingsTarget::Chart => 1,
        SettingsTarget::Window => 2,
        SettingsTarget::Workspace => 3,
        SettingsTarget::Defaults => 4,
        SettingsTarget::Preset => 5,
    }
}

const EXPECTED_VARIANT: &str =
    "a settings variant: 0 all, 1 symbol, 2 timeframe or 3 symbol and timeframe";
const VARIANTS: &[SettingsVariant] = &[
    SettingsVariant::All,
    SettingsVariant::Symbol,
    SettingsVariant::Timeframe,
    SettingsVariant::SymbolAndTimeframe,
];

const fn variant_tag(variant: SettingsVariant) -> u64 {
    match variant {
        SettingsVariant::All => 0,
        SettingsVariant::Symbol => 1,
        SettingsVariant::Timeframe => 2,
        SettingsVariant::SymbolAndTimeframe => 3,
    }
}

const EXPECTED_VIEW: &str = "a form's view: 0 primary or 1 full";
const VIEWS: &[FormView] = &[FormView::Primary, FormView::Full];

const fn view_tag(view: FormView) -> u64 {
    match view {
        FormView::Primary => 0,
        FormView::Full => 1,
    }
}

#[cfg(test)]
mod tests;
