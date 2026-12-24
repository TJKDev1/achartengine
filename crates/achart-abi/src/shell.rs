//! The shell role's messages: what the host sends the shell, what it answers, and the host calls
//! it arranges the app with (ADR 0064).
//!
//! The shell is one plugin instance outside the graph that arranges every window. The host sends
//! it a [`ShellRequest`], which it answers with a [`ShellResponse`]:
//!
//! - **Theme**, with [`ThemeValues`] as a panel gets them, answered with Done;
//! - **Input**, with a [`ShellInput`]: one event in a window, answered with a [`Handled`];
//! - **Start**, with the state it saved last or `None`, answered with Done;
//! - **Installed**, with the [`Installed`] panel and tool plugins, the active tool and the
//!   commands, answered with Done;
//! - **View**, with a [`WindowView`] of one window, answered with a [`ShellViewed`];
//! - **Command**, with one of the shell's own commands as a [`ShellCommand`], answered with
//!   Done;
//! - **Save**, answered with its state as bytes.
//!
//! Theme and Input have the panel's tags and encodings (ADR 0063), with the Input's window set
//! and, for a secondary-button press on a chart, the chart. While it handles an Input that
//! [`acts`](ShellInput::acts), or a Command, the shell may make the [`ShellCall`]s, which the host
//! answers at once with [`HostResponse::Value`](crate::HostResponse::Value).
//!
//! A node of the graph is named by its number, a window by its [`WindowId`] and a chart by its
//! [`ChartId`] (ADR 0062). Draw commands, rectangles and events are encoded as the panel's are.

pub(crate) mod call;

use achart_core::{ChartId, MAX_CHART_ID, MAX_WINDOW_ID, WindowId};
use achart_draw::input::{Button, Input, KeyState, PointerAction, TextEvent};
use achart_draw::{Command, Point, Rect};
use achart_view::{
    Area, ChangeDirection, ChangeSince, ChartLayout, LinkGroup, Readout, ReadoutChange, Span,
};
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

pub use call::{
    CommandName, FormView, MAX_SYMBOL_BYTES, MAX_TIMEFRAME_BYTES, SettingsTarget, SettingsVariant,
    ShellCall, ShellCallAnswer,
};
pub(crate) use call::{is_shell_call, read_anchor};

use crate::ConnectionState;
use crate::commands::{Availability, Chord, MenuContext};
use crate::manifest::valid_id;
use crate::message::ERROR;
use crate::panel::{
    DONE, Event, HANDLED, Handled, INPUT, TextArea, ThemeValues, read_event, read_handled,
    read_step, read_text_area, read_theme, write_commands, write_event, write_handled,
    write_text_area, write_theme,
};
use crate::read::{Reader, malformed};
use crate::tool::{
    read_commands, read_list, read_point, read_rect, write_bin, write_point, write_rect,
};
use crate::write::Writer;
use crate::{DecodeError, TooLarge};

/// The most bytes the shell's state may take, as its answer to Save gives it.
///
/// The app writes the state into the workspace file as hex on every save, so a state of this
/// size adds 128 KiB to it. A shell keeps which tabs, sidebars and lists are open, a few hundred
/// bytes a window, so the limit holds the layout of hundreds of windows. The host fails a Save
/// with a larger state, and the app keeps the state it had.
pub const MAX_SHELL_STATE_BYTES: usize = 64 * 1024;

// The tags of `ShellRequest`'s own variants, after the panel's; Theme and Input are the panel's.
const THEME: u64 = crate::panel::THEME;
pub(crate) const START: u64 = 12;
/// The installed panel plugins and the commands, named apart from a source's catalog.
pub(crate) const INSTALLED: u64 = 13;
pub(crate) const VIEW: u64 = 14;
pub(crate) const COMMAND: u64 = 15;
pub(crate) const SAVE: u64 = 16;

// The tags of `ShellResponse`'s own variants; Done and Handled are the panel's.
pub(crate) const VIEWED: u64 = 13;
pub(crate) const SAVED: u64 = 14;

// The wire values of a change's direction.
const DIRECTION_UP: u64 = 0;
const DIRECTION_DOWN: u64 = 1;
const DIRECTION_FLAT: u64 = 2;

// The wire values of what a change is measured from.
const SINCE_BAR: u64 = 0;
const SINCE_SESSION_CLOSE: u64 = 1;
const SINCE_DAY: u64 = 2;

/// A message from the host to the shell.
#[derive(Clone, Debug, PartialEq)]
pub enum ShellRequest {
    /// The theme's resolved lengths and durations, as a panel's Theme carries them. The host
    /// sends it after Start and whenever one of them changes. The shell answers
    /// [`ShellResponse::Done`].
    Theme(ThemeValues),
    /// One input event in a window, answered with [`ShellResponse::Handled`].
    Input(ShellInput),
    /// Starts the shell with the state it saved last in this workspace, or `None`, answered
    /// with [`ShellResponse::Done`]. The first message the shell gets.
    Start(Option<Vec<u8>>),
    /// The installed panel and tool plugins, the active tool and every command, sent after
    /// Start and again when a plugin is installed or removed, the keymap changes, a toggle's
    /// state changes or another tool becomes active. The shell answers [`ShellResponse::Done`].
    Installed(Installed),
    /// Asks the shell to arrange one window, answered with [`ShellResponse::Viewed`].
    View(WindowView),
    /// Runs one of the shell's own commands, answered with [`ShellResponse::Done`].
    Command(ShellCommand),
    /// Asks for the shell's state, to save in the workspace, answered with
    /// [`ShellResponse::Saved`].
    Save,
}

impl ShellRequest {
    /// Encodes the request.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Self::Theme(theme) => {
                writer.array(5);
                writer.uint(THEME);
                write_theme(&mut writer, theme);
            }
            Self::Input(input) => {
                writer.array(4);
                writer.uint(INPUT);
                writer.uint(input.window.0);
                write_event(&mut writer, &input.event);
                write_chart_or_nil(&mut writer, input.chart);
            }
            Self::Start(state) => {
                writer.array(2);
                writer.uint(START);
                match state {
                    Some(state) => write_bin(&mut writer, state),
                    None => writer.nil(),
                }
            }
            Self::Installed(installed) => {
                writer.array(5);
                writer.uint(INSTALLED);
                write_installed(&mut writer, installed);
            }
            Self::View(view) => {
                writer.array(12);
                writer.uint(VIEW);
                write_window_view(&mut writer, view);
            }
            Self::Command(command) => {
                writer.array(3);
                writer.uint(COMMAND);
                writer.str(&command.command);
                writer.uint(command.window.0);
            }
            Self::Save => {
                writer.array(1);
                writer.uint(SAVE);
            }
        }
        writer.finish()
    }

    /// Decodes a request.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one shell request.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a shell request: an array")?;
        let tag = reader.uint("a shell request's tag: 9 or 11 to 16")?;
        let request = match (tag, fields) {
            (THEME, 5) => Self::Theme(read_theme(&mut reader)?),
            (INPUT, 4) => Self::Input(read_input(&mut reader)?),
            (START, 2) => Self::Start(if reader.nil() {
                None
            } else {
                Some(reader.bin("a saved state: a bin or nil")?.to_vec())
            }),
            (INSTALLED, 5) => Self::Installed(read_installed(&mut reader)?),
            (VIEW, 12) => Self::View(read_window_view(&mut reader)?),
            (COMMAND, 3) => Self::Command(ShellCommand {
                command: read_id(&mut reader, EXPECTED_COMMAND_ID)?.into(),
                window: read_window(&mut reader)?,
            }),
            (SAVE, 1) => Self::Save,
            _ => {
                return Err(malformed(
                    "a shell request: tag 9 or 11 to 16, with its fields",
                    0,
                ));
            }
        };
        reader.end()?;
        Ok(request)
    }
}

/// The shell's answer to a [`ShellRequest`].
#[derive(Clone, Debug, PartialEq)]
pub enum ShellResponse {
    /// The answer to Theme, Start, Installed and Command.
    Done,
    /// The answer to Input: what the event did to the shell. Its `wake` is always false, since
    /// the shell is no node; an answer with it doesn't decode.
    Handled(Handled),
    /// The answer to View: the window's items.
    Viewed(ShellViewed),
    /// The answer to Save: the shell's state, at most [`MAX_SHELL_STATE_BYTES`], which the host
    /// keeps in the workspace and gives back in Start.
    Saved(Vec<u8>),
    /// Why the shell couldn't do what the request asked. It crosses as the compute messages'
    /// error does, `[2, message: str]`.
    Error(String),
}

impl ShellResponse {
    /// Encodes the response.
    ///
    /// # Errors
    ///
    /// [`TooLarge`] if a length doesn't fit in a `u32`.
    pub fn encode(&self) -> Result<Vec<u8>, TooLarge> {
        let mut writer = Writer::new();
        match self {
            Self::Done => {
                writer.array(1);
                writer.uint(DONE);
            }
            Self::Handled(handled) => {
                writer.array(5);
                writer.uint(HANDLED);
                write_handled(&mut writer, *handled);
            }
            Self::Viewed(viewed) => {
                writer.array(3);
                writer.uint(VIEWED);
                write_viewed(&mut writer, viewed);
            }
            Self::Saved(state) => {
                writer.array(2);
                writer.uint(SAVED);
                write_bin(&mut writer, state);
            }
            Self::Error(message) => {
                writer.array(2);
                writer.uint(ERROR);
                writer.str(message);
            }
        }
        writer.finish()
    }

    /// Decodes a response.
    ///
    /// # Errors
    ///
    /// A [`DecodeError`] if `bytes` isn't exactly one shell response, such as a Handled that
    /// asks to wake a node or a Viewed that breaks [`ShellViewed`]'s rules.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(bytes);
        let fields = reader.array("a shell response: an array")?;
        let tag = reader.uint("a shell response's tag: 2, 10 or 12 to 14")?;
        let response = match (tag, fields) {
            (DONE, 1) => Self::Done,
            (HANDLED, 5) => {
                let at = reader.at();
                let handled = read_handled(&mut reader)?;
                if handled.wake {
                    return Err(malformed("a shell's handled input: wake false", at));
                }
                Self::Handled(handled)
            }
            (VIEWED, 3) => Self::Viewed(read_viewed(&mut reader)?),
            (SAVED, 2) => Self::Saved(reader.bin("a shell's state: a bin")?.to_vec()),
            (ERROR, 2) => Self::Error(reader.str("an error message: a str")?.into()),
            _ => {
                return Err(malformed(
                    "a shell response: tag 2, 10 or 12 to 14, with its fields",
                    0,
                ));
            }
        };
        reader.end()?;
        Ok(response)
    }
}

/// One input event in a window, in the window's pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellInput {
    /// The window the event happened in.
    pub window: WindowId,
    /// The event.
    pub event: Event,
    /// The chart a secondary-button press landed on, which goes to the shell so it can draw the
    /// chart's context menu, or `None` for any other event. Only a secondary-button press may
    /// carry one.
    pub chart: Option<ChartId>,
}

impl ShellInput {
    /// Whether the shell may make its [`ShellCall`]s while it handles this event: a button
    /// press or release, a key press, which includes the platform's repeats of a held key, or
    /// typed text, the input method's preedit or committed text (ADR 0064). A pointer move, the
    /// pointer leaving, a wheel, a touch, a key coming up, and focus gained or lost act for no
    /// one, so the host refuses the calls during them.
    #[must_use]
    pub fn acts(&self) -> bool {
        match &self.event {
            Event::Input(Input::Pointer(pointer)) => match pointer.action {
                PointerAction::Pressed(_) | PointerAction::Released(_) => true,
                PointerAction::Moved | PointerAction::Left => false,
            },
            Event::Input(Input::Key(key)) => match key.state {
                KeyState::Pressed | KeyState::Repeated => true,
                KeyState::Released => false,
            },
            Event::Input(Input::Wheel(_) | Input::Touch(_)) => false,
            Event::Text(text) => match text {
                TextEvent::Preedit { .. } | TextEvent::Commit(_) => true,
                TextEvent::FocusGained | TextEvent::FocusLost => false,
            },
        }
    }
}

/// The installed plugins that have a panel or a tool, the active tool, and every command, which
/// an Installed request carries so the shell can offer "add panel", a rail of drawing tools, a
/// list of commands and context menus.
///
/// [`active_tool`](Self::active_tool) names one of [`tools`](Self::tools) or nothing; an
/// Installed that breaks this doesn't decode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Installed {
    /// Each plugin with the panel role, by its id.
    pub panels: Vec<PanelPlugin>,
    /// Every command of the app and of the installed plugins.
    pub commands: Vec<InstalledCommand>,
    /// Each plugin with the tool role, by its id (ADR 0048).
    pub tools: Vec<ToolPlugin>,
    /// The id of the tool the next press on a chart draws with, or `None` when no tool is
    /// active.
    pub active_tool: Option<String>,
}

/// Prefix of the app command that selects a drawing tool by plugin id (ADR 0064).
pub const TOOL_USE_COMMAND: &str = "tool.use.";

impl Installed {
    /// Whether the shell may select `plugin`. Unlisted tools are hidden. A listed tool
    /// follows its app command's availability, or is enabled when the app offers no command.
    #[must_use]
    pub fn tool_availability(&self, plugin: &str) -> Availability {
        if !self.tools.iter().any(|tool| tool.plugin == plugin) {
            return Availability::Hidden;
        }
        self.commands
            .iter()
            .find(|command| {
                command.plugin.is_none()
                    && command.id.strip_prefix(TOOL_USE_COMMAND) == Some(plugin)
            })
            .map_or(Availability::Enabled, |command| command.availability)
    }

    /// Whether `plugin` is the active tool, so a rail marks its button.
    #[must_use]
    pub fn is_active_tool(&self, plugin: &str) -> bool {
        self.active_tool.as_deref() == Some(plugin)
    }
}

/// A plugin with the panel role, which the shell may open with
/// [`ShellCall::OpenPanel`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelPlugin {
    /// The plugin's id.
    pub plugin: String,
    /// The name the app shows for it: its manifest's display name, or its id without one.
    pub name: String,
}

/// A plugin with the tool role, a kind of drawing (ADR 0048).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolPlugin {
    /// The plugin's id, which is also the kind of the drawings it makes.
    pub plugin: String,
    /// The name the app shows for it: its manifest's display name, or its id without one.
    pub name: String,
    /// Its manifest's icon, the name of an `achart-ui` `Icon` such as `trend-line`, if it
    /// declares one. The shell looks it up with `Icon::from_name`, and shows
    /// [`name`](Self::name) for an icon it doesn't have.
    pub icon: Option<String>,
}

/// A command the user can run, with what the keymap binds it to and the context menus it is in.
///
/// [`chord_labels`](Self::chord_labels) has one label for each of [`chords`](Self::chords);
/// a command that breaks this doesn't decode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledCommand {
    /// The plugin that offers it, or `None` for the app's own.
    pub plugin: Option<String>,
    /// Its id, which follows [`valid_id`]'s rule.
    pub id: String,
    /// What the app shows for it.
    pub title: String,
    /// The chords that run it, as the keymap has them now, the user's changes included.
    pub chords: Vec<Chord>,
    /// Each of [`chords`](Self::chords) written as the host's platform shows it, such as `⌘K`
    /// on macOS and `Ctrl+K` elsewhere, in the same order, so a shell never formats a chord.
    pub chord_labels: Vec<String>,
    /// The context menus it is in (ADR 0052).
    pub menus: Vec<MenuContext>,
    /// Whether the command, a toggle, is on, or `None` if it isn't a toggle or its state is
    /// unknown (ADR 0078).
    pub on: Option<bool>,
    /// Whether the user can see and run it now: a menu or the rail shows a disabled command
    /// greyed and leaves out a hidden one, and the host refuses to run either (ADR 0078).
    pub availability: Availability,
}

impl InstalledCommand {
    /// The label of the first chord that runs the command, which a button or a menu row shows
    /// as its shortcut, or `None` if no chord runs it.
    #[must_use]
    pub fn shortcut(&self) -> Option<&str> {
        self.chord_labels.first().map(String::as_str)
    }
}

/// One window, as a View request gives it to the shell to arrange.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowView {
    /// The window.
    pub window: WindowId,
    /// The window's width, in pixels.
    pub width: f32,
    /// The window's height, in pixels.
    pub height: f32,
    /// The area inside the host's title-bar controls and frame, which the shell arranges.
    pub content: Rect,
    /// The part of the title bar the host draws that the shell may draw in, or `None` with the
    /// system's title bar.
    pub title_bar: Option<Rect>,
    /// The window's charts, in the order of its layout.
    pub charts: Vec<WindowChart>,
    /// The window's panels.
    pub panels: Vec<WindowPanel>,
    /// The chart to mark as active, one of [`charts`](Self::charts): the one that has the
    /// [`keyboard`](Self::keyboard) or had it last. A chart shown alone is always the one, unless the
    /// shell just gave the keyboard to a hidden chart: that one stays active if the answer to this
    /// View shows it. `None` while the window shows no chart.
    pub active: Option<ChartId>,
    /// The chart the pointer is over, one of [`charts`](Self::charts), such as to outline it before
    /// the user presses it. `None` while the pointer is over none of them: over a divider, a panel,
    /// a region of the shell or one of the host's own controls, or outside the window. A finger
    /// never counts.
    ///
    /// While the user drags something, it stays what it was when the drag began, also `None`: from
    /// a chart, a divider, a panel or the shell, or with a drawing in progress. It follows the
    /// pointer again after the release. It is `None` at once if the pointer leaves the window, also
    /// in a drag, or the chart closes. A button that the host draws in an empty chart counts as the
    /// chart.
    ///
    /// A change sends a View, and a move inside a chart doesn't. If something opens or closes over
    /// a chart while the pointer rests there, it may change only once the pointer moves.
    pub hovered: Option<ChartId>,
    /// What has the window's keyboard.
    pub keyboard: KeyboardTarget,
    /// The time zone the window's charts show times in, which a status bar names.
    pub zone: ZoneLabel,
}

/// A time zone as a status bar names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneLabel {
    /// Its IANA name, such as `Europe/Berlin`, or `UTC`.
    pub name: String,
    /// Its UTC offset at the host's last step, written in the locale: `UTC+02:00`, or `UTC`
    /// for an offset of 0.
    pub offset: String,
}

impl ZoneLabel {
    /// UTC, which a host without a time zone shows times in.
    #[must_use]
    pub fn utc() -> Self {
        Self {
            name: "UTC".into(),
            offset: "UTC".into(),
        }
    }
}

/// A chart of a window, as a View lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowChart {
    /// The chart.
    pub id: ChartId,
    /// Its symbol, such as `BTCUSDT`.
    pub symbol: String,
    /// Its timeframe, such as `1h`.
    pub timeframe: String,
    /// The link group it is in, or `None`.
    pub link: Option<LinkGroup>,
    /// The corner readout: the first series' value at the crosshair or at the last row, with
    /// its change since the row before, each written with the locale and the column's
    /// decimals (ADR 0076), or `None` when the chart has no series to read.
    pub readout: Option<Readout>,
    /// Where the chart's data comes from, or `None` when the chart has no series to read.
    pub source: Option<ChartSource>,
    /// Where the chart is in the window's layout. [`LayoutPart::rect_in`] gives its pixels.
    pub part: LayoutPart,
}

/// Where a chart is in its window's layout, each edge as a fraction of it: 0 is the layout's left or
/// top edge, and 1 its right or bottom one.
///
/// It follows from the layout alone, so it is the same at every window size. Neighbours share the
/// edge between them, where the divider is drawn. Each edge is 0 to 1, with `left` <= `right` and
/// `top` <= `bottom`.
///
/// A shell that shows the layout with a [`Charts`](Item::Charts) item gets each chart's pixels from
/// [`area_in`](Self::area_in) or [`rect_in`](Self::rect_in), such as to write its symbol over it:
///
/// ```
/// use achart_abi::shell::{Item, WindowView};
/// use achart_draw::{Point, Rect};
///
/// /// The item that shows every chart of `view` in `area`, and where to write each one's symbol.
/// fn charts(view: &WindowView, area: Rect) -> (Item, Vec<(&str, Point)>) {
///     let labels = view.charts.iter().map(|chart| {
///         let place = chart.part.rect_in(area);
///         (chart.symbol.as_str(), Point::new(place.x + 8.0, place.y + 20.0))
///     });
///     let item = Item::Charts {
///         area,
///         chart: None,
///         legend: None,
///         header_width: None,
///         by_chart: Vec::new(),
///     };
///     (item, labels.collect())
/// }
/// ```
///
/// A chart that an item shows alone fills the item, so this doesn't apply to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutPart {
    /// The left edge.
    pub left: f64,
    /// The top edge.
    pub top: f64,
    /// The right edge.
    pub right: f64,
    /// The bottom edge.
    pub bottom: f64,
}

impl LayoutPart {
    /// The whole layout, as a window's only chart has it.
    pub const WHOLE: Self = Self {
        left: 0.0,
        top: 0.0,
        right: 1.0,
        bottom: 1.0,
    };

    /// Each chart of `layout` with its part, in the layout's order, for the host to put in a View.
    #[must_use]
    pub fn of_layout(layout: &ChartLayout) -> Vec<(ChartId, Self)> {
        let unit = Span::new(0.0, 1.0);
        // Rounding can put the edge between two charts a step past the end of the split they are in,
        // which a chart far thinner than a pixel then starts behind.
        let ordered = |span: Span| {
            let end = span.end.min(1.0);
            (span.start.min(end), end)
        };
        layout
            .areas(Area { x: unit, y: unit })
            .into_iter()
            .map(|(id, area)| {
                let ((left, right), (top, bottom)) = (ordered(area.x), ordered(area.y));
                let part = Self {
                    left,
                    top,
                    right,
                    bottom,
                };
                (id, part)
            })
            .collect()
    }

    /// The chart's area in pixels when a [`Charts`](Item::Charts) item shows the layout in `charts`:
    /// the same edges the host draws it with.
    ///
    /// The host cuts an item's area to the window's content area, so give the part inside it.
    ///
    /// The edges are `f64`s, so each of them falls on the device pixel the host's does. A [`Rect`] has
    /// a width in place of its right edge, and adding that up as `f32`s can end a pixel beside it.
    /// Where that doesn't matter, [`rect_in`](Self::rect_in) is easier to draw with.
    #[must_use]
    pub fn area_in(self, charts: Rect) -> Area {
        let along = |start: f32, length: f32, from: f64, to: f64| {
            // The host adds the length as an `f32` too.
            let (first, last) = (f64::from(start), f64::from(start + length));
            let at = |edge: f64| first + (last - first) * edge;
            Span::new(at(from), at(to))
        };
        Area {
            x: along(charts.x, charts.width, self.left, self.right),
            y: along(charts.y, charts.height, self.top, self.bottom),
        }
    }

    /// [`area_in`](Self::area_in) as a [`Rect`], such as for a label at the chart's top left, which it
    /// keeps on its pixel. Its right and bottom edge can be a device pixel off.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "pixel positions fit an f32 to well under a pixel"
    )]
    pub fn rect_in(self, charts: Rect) -> Rect {
        let Area { x, y } = self.area_in(charts);
        Rect {
            x: x.start as f32,
            y: y.start as f32,
            width: (x.end - x.start) as f32,
            height: (y.end - y.start) as f32,
        }
    }
}

/// Where a chart's data comes from: the source node its first series reads, through any
/// transforms between them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChartSource {
    /// The name the app shows for the source's plugin: its manifest's display name, such as
    /// `Kraken`, or its id without one.
    pub name: String,
    /// How the source's connection stands, as it last reported it, or `None` if it hasn't
    /// reported since it started or last failed, as a source that reads a file never does.
    pub connection: Option<ConnectionState>,
    /// The timeframes the source can load, as [`ShellCall::SetTimeframe`] takes them, such as
    /// `5m`, in the source's order. Empty if its settings don't say, and then the app answers the
    /// call.
    pub timeframes: Vec<String>,
}

/// A panel of a window, as a View lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowPanel {
    /// The panel's node.
    pub node: u64,
    /// The panel's plugin.
    pub plugin: String,
    /// The title from the panel's last View.
    pub title: String,
}

/// What has a window's keyboard: a chart, a panel or the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardTarget {
    /// The shell, which then gets the window's keys and text.
    Shell,
    /// A chart of the window. A hidden one keeps the keyboard only if the shell's next View shows it.
    Chart(ChartId),
    /// A panel of the window, by its node.
    Panel(u64),
}

/// One of the shell's own commands, which the user ran in a window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellCommand {
    /// The command's id, as the shell declares it.
    pub command: String,
    /// The window the user ran it in.
    pub window: WindowId,
}

/// The shell's answer to a View: the window's items in the order they're drawn, later on top.
///
/// The items name only charts and panels the View listed. A window's layout is shown at most
/// once, and with it no chart alone; a chart is shown alone at most once, and a panel at most
/// once. An answer that breaks one of these rules doesn't decode, apart from naming what the View
/// didn't list, which the host checks. A chart or panel the items leave out is hidden.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShellViewed {
    /// The items, bottom first.
    pub items: Vec<Item>,
    /// Where the shell's focused text field is, in the window's pixels, or `None`.
    pub text_area: Option<TextArea>,
}

/// One thing the shell puts in a window. Areas and draw commands are in the window's pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// What the shell draws itself. It has no area of its own: the host clips the draw list
    /// and the regions to the window's content area and its title-bar area, the parts it gives
    /// the shell, and draws its own marks and controls after every item, so a drawing can't
    /// cover them (ADR 0064's amendment).
    Drawing {
        /// The step of the ladder of surfaces it draws on, 0 to
        /// [`Theme::TOP_STEP`](achart_draw::theme::Theme::TOP_STEP).
        step: u8,
        /// The draw list.
        commands: Vec<Command>,
        /// Where the shell takes the pointer. A point in none goes on to the items below.
        regions: Vec<Rect>,
    },
    /// The window's charts in an area: the whole layout, with its dividers, or one chart alone.
    Charts {
        /// The area.
        area: Rect,
        /// The chart shown alone, or `None` for the whole layout.
        chart: Option<ChartId>,
        /// Where each chart's legend starts, from the top-left of its area, or `None` where
        /// the chart puts it. A shell that draws over the corner, such as a large price, moves
        /// the legend below what it draws: `x` is the left edge of the legend in every pane,
        /// and `y` the top of its first line in the top pane (`ChartView::set_legend_origin`).
        /// Each is finite and at least 0.
        legend: Option<Point>,
        /// The width of the header, which is what the shell draws above the legend, from the
        /// legend's left edge, or `None` without one. The last-price line starts right of the
        /// header or the legend, whichever is wider, where it would cross them
        /// (`ChartView::set_header_width`). It counts only with `legend`, and is finite and at least
        /// 0.
        ///
        /// Send a width that holds still. A header that shows the price at the crosshair changes its
        /// width with the pointer, and the line's start would follow. Round it up, or send the widest
        /// it has been.
        header_width: Option<f32>,
        /// The legend and the header of single charts, such as in a split, where a narrow chart's
        /// header takes two lines and another's one. A chart without an entry has the item's
        /// `legend` and `header_width`.
        ///
        /// Each chart has at most one entry, and is one the View listed. An entry for a chart that
        /// the item doesn't show does nothing, so a shell can always send those of all its charts.
        by_chart: Vec<ChartHeader>,
    },
    /// A panel in an area.
    Panel {
        /// The panel's node.
        node: u64,
        /// The area.
        area: Rect,
        /// The step of the ladder of surfaces the panel sits on.
        step: u8,
    },
}

/// Where the legend of one chart of a [`Charts`](Item::Charts) item starts, and how wide the header
/// above it is. It replaces both values of the item for this chart, also where it says `None`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartHeader {
    /// The chart.
    pub chart: ChartId,
    /// Where its legend starts, as in the item's `legend`. `None` leaves it where the chart puts
    /// it, even if the item has an origin. To change only the width, repeat the item's.
    pub legend: Option<Point>,
    /// The width of its header, as in the item's `header_width`, or `None` without a header. It
    /// counts only with a `legend` in this entry, never with the item's.
    pub header_width: Option<f32>,
}

// The tags of an item.
const DRAWING: u64 = 0;
const CHARTS: u64 = 1;
const PANEL: u64 = 2;

// The tags of a keyboard target.
const TARGET_SHELL: u64 = 0;
const TARGET_CHART: u64 = 1;
const TARGET_PANEL: u64 = 2;

const EXPECTED_WINDOW: &str = "a window: an integer below 2^53";
const EXPECTED_CHART: &str = "a chart: an integer below 2^53";
const EXPECTED_NODE: &str = "a node: an integer";
const EXPECTED_COMMAND_ID: &str = "a command's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";
const EXPECTED_PLUGIN_ID: &str = "a plugin's id: 1 to 64 bytes of a-z, 0-9, '.', '-' and '_'";

pub(crate) fn read_window(reader: &mut Reader<'_>) -> Result<WindowId, DecodeError> {
    let at = reader.at();
    let id = reader.uint(EXPECTED_WINDOW)?;
    if id >= MAX_WINDOW_ID {
        return Err(malformed(EXPECTED_WINDOW, at));
    }
    Ok(WindowId(id))
}

pub(crate) fn read_chart(reader: &mut Reader<'_>) -> Result<ChartId, DecodeError> {
    let at = reader.at();
    let id = reader.uint(EXPECTED_CHART)?;
    if id >= MAX_CHART_ID {
        return Err(malformed(EXPECTED_CHART, at));
    }
    Ok(ChartId(id))
}

pub(crate) fn read_node(reader: &mut Reader<'_>) -> Result<u64, DecodeError> {
    reader.uint(EXPECTED_NODE)
}

/// Reads a str that must pass [`valid_id`].
pub(crate) fn read_id<'a>(
    reader: &mut Reader<'a>,
    expected: &'static str,
) -> Result<&'a str, DecodeError> {
    let at = reader.at();
    let id = reader.str(expected)?;
    if !valid_id(id) {
        return Err(malformed(expected, at));
    }
    Ok(id)
}

pub(crate) fn read_plugin_id<'a>(reader: &mut Reader<'a>) -> Result<&'a str, DecodeError> {
    read_id(reader, EXPECTED_PLUGIN_ID)
}

pub(crate) fn read_command_id<'a>(reader: &mut Reader<'a>) -> Result<&'a str, DecodeError> {
    read_id(reader, EXPECTED_COMMAND_ID)
}

fn write_chart_or_nil(writer: &mut Writer, chart: Option<ChartId>) {
    match chart {
        Some(chart) => writer.uint(chart.0),
        None => writer.nil(),
    }
}

fn read_chart_or_nil(reader: &mut Reader<'_>) -> Result<Option<ChartId>, DecodeError> {
    if reader.nil() {
        Ok(None)
    } else {
        read_chart(reader).map(Some)
    }
}

/// Reads an Input's window, event and chart. Only a secondary-button press may name a chart.
fn read_input(reader: &mut Reader<'_>) -> Result<ShellInput, DecodeError> {
    const EXPECTED: &str = "the chart under a secondary-button press: nil for any other event";
    let window = read_window(reader)?;
    let event = read_event(reader)?;
    let at = reader.at();
    let chart = read_chart_or_nil(reader)?;
    let secondary_press = matches!(
        event,
        Event::Input(Input::Pointer(pointer))
            if pointer.action == PointerAction::Pressed(Button::Secondary)
    );
    if chart.is_some() && !secondary_press {
        return Err(malformed(EXPECTED, at));
    }
    Ok(ShellInput {
        window,
        event,
        chart,
    })
}

/// Writes `panels, commands, tools, active tool or nil` into the caller's array.
fn write_installed(writer: &mut Writer, installed: &Installed) {
    writer.array(installed.panels.len());
    for panel in &installed.panels {
        writer.array(2);
        writer.str(&panel.plugin);
        writer.str(&panel.name);
    }
    writer.array(installed.commands.len());
    for command in &installed.commands {
        writer.array(8);
        match &command.plugin {
            Some(plugin) => writer.str(plugin),
            None => writer.nil(),
        }
        writer.str(&command.id);
        writer.str(&command.title);
        writer.array(command.chords.len());
        for chord in &command.chords {
            chord.write(writer);
        }
        writer.array(command.chord_labels.len());
        for label in &command.chord_labels {
            writer.str(label);
        }
        writer.array(command.menus.len());
        for menu in &command.menus {
            writer.uint(menu.tag());
        }
        match command.on {
            Some(on) => writer.bool(on),
            None => writer.nil(),
        }
        writer.uint(command.availability.tag());
    }
    writer.array(installed.tools.len());
    for tool in &installed.tools {
        writer.array(3);
        writer.str(&tool.plugin);
        writer.str(&tool.name);
        match &tool.icon {
            Some(icon) => writer.str(icon),
            None => writer.nil(),
        }
    }
    match &installed.active_tool {
        Some(tool) => writer.str(tool),
        None => writer.nil(),
    }
}

/// Reads what [`write_installed`] wrote.
fn read_installed(reader: &mut Reader<'_>) -> Result<Installed, DecodeError> {
    let panels = read_list(reader, "panel plugins: an array", |reader| {
        reader.fields(2, "a panel plugin: [plugin: str, name: str]")?;
        Ok(PanelPlugin {
            plugin: read_plugin_id(reader)?.into(),
            name: reader.str("a plugin's name: a str")?.into(),
        })
    })?;
    let commands = read_list(reader, "commands: an array", read_installed_command)?;
    let tools = read_list(reader, "tool plugins: an array", |reader| {
        reader.fields(
            3,
            "a tool plugin: [plugin: str, name: str, icon: str or nil]",
        )?;
        Ok(ToolPlugin {
            plugin: read_plugin_id(reader)?.into(),
            name: reader.str("a plugin's name: a str")?.into(),
            icon: if reader.nil() {
                None
            } else {
                Some(reader.str("an icon's name: a str or nil")?.into())
            },
        })
    })?;
    let active_tool = read_active_tool(reader, &tools)?;
    Ok(Installed {
        panels,
        commands,
        tools,
        active_tool,
    })
}

/// Reads the active tool, which is nil or one of `tools`.
fn read_active_tool(
    reader: &mut Reader<'_>,
    tools: &[ToolPlugin],
) -> Result<Option<String>, DecodeError> {
    const EXPECTED: &str = "the active tool: nil or the id of a listed tool plugin";
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    let active = reader.str(EXPECTED)?;
    if tools.iter().any(|tool| tool.plugin == active) {
        Ok(Some(active.into()))
    } else {
        Err(malformed(EXPECTED, at))
    }
}

fn read_installed_command(reader: &mut Reader<'_>) -> Result<InstalledCommand, DecodeError> {
    const EXPECTED_MENU: &str = "a context menu: 0 a chart's plot or 1 a node";
    const EXPECTED_LABELS: &str = "chord labels: an array of one str for each chord";
    reader.fields(
        8,
        "a command: [plugin: str or nil, id: str, title: str, chords, chord labels, menus, \
         on: bool or nil, availability]",
    )?;
    let plugin = if reader.nil() {
        None
    } else {
        Some(read_plugin_id(reader)?.into())
    };
    let id = read_command_id(reader)?.into();
    let title = reader.str("a command's title: a str")?.into();
    let chords = read_list(reader, "chords: an array", Chord::read)?;
    let at = reader.at();
    let chord_labels = read_list(reader, EXPECTED_LABELS, |reader| {
        Ok(String::from(reader.str(EXPECTED_LABELS)?))
    })?;
    if chord_labels.len() != chords.len() {
        return Err(malformed(EXPECTED_LABELS, at));
    }
    let menus = read_list(reader, "context menus: an array", |reader| {
        let at = reader.at();
        MenuContext::from_tag(reader.uint(EXPECTED_MENU)?).ok_or(malformed(EXPECTED_MENU, at))
    })?;
    let on = if reader.nil() {
        None
    } else {
        Some(reader.bool("whether a toggle is on: a bool or nil")?)
    };
    let availability = Availability::read(reader)?;
    Ok(InstalledCommand {
        plugin,
        id,
        title,
        chords,
        chord_labels,
        menus,
        on,
        availability,
    })
}

/// Writes `window, size, content, title bar or nil, charts, panels, active chart or nil, keyboard
/// target, zone` into the caller's array.
fn write_window_view(writer: &mut Writer, view: &WindowView) {
    writer.uint(view.window.0);
    writer.array(2);
    writer.f32(view.width);
    writer.f32(view.height);
    write_rect(writer, view.content);
    match view.title_bar {
        Some(area) => write_rect(writer, area),
        None => writer.nil(),
    }
    writer.array(view.charts.len());
    for chart in &view.charts {
        writer.array(7);
        writer.uint(chart.id.0);
        writer.str(&chart.symbol);
        writer.str(&chart.timeframe);
        match chart.link {
            Some(group) => writer.uint(group.0),
            None => writer.nil(),
        }
        match &chart.readout {
            Some(readout) => write_readout(writer, readout),
            None => writer.nil(),
        }
        match &chart.source {
            Some(source) => {
                writer.array(3);
                writer.str(&source.name);
                match source.connection {
                    Some(state) => writer.uint(state.tag()),
                    None => writer.nil(),
                }
                writer.array(source.timeframes.len());
                for timeframe in &source.timeframes {
                    writer.str(timeframe);
                }
            }
            None => writer.nil(),
        }
        write_part(writer, chart.part);
    }
    writer.array(view.panels.len());
    for panel in &view.panels {
        writer.array(3);
        writer.uint(panel.node);
        writer.str(&panel.plugin);
        writer.str(&panel.title);
    }
    write_chart_or_nil(writer, view.active);
    write_chart_or_nil(writer, view.hovered);
    write_keyboard_target(writer, view.keyboard);
    writer.array(2);
    writer.str(&view.zone.name);
    writer.str(&view.zone.offset);
}

/// Reads what [`write_window_view`] wrote.
fn read_window_view(reader: &mut Reader<'_>) -> Result<WindowView, DecodeError> {
    let window = read_window(reader)?;
    reader.fields(2, "a window's size: [width: f32, height: f32]")?;
    let width = reader.f32("a width: an f32")?;
    let height = reader.f32("a height: an f32")?;
    let content = read_rect(reader)?;
    let title_bar = if reader.nil() {
        None
    } else {
        Some(read_rect(reader)?)
    };
    let charts = read_list(reader, "charts: an array", read_window_chart)?;
    let panels = read_list(reader, "panels: an array", |reader| {
        reader.fields(3, "a panel: [node, plugin: str, title: str]")?;
        Ok(WindowPanel {
            node: read_node(reader)?,
            plugin: read_plugin_id(reader)?.into(),
            title: reader.str("a panel's title: a str")?.into(),
        })
    })?;
    let active = read_listed_chart(reader, &charts)?;
    let hovered = read_listed_chart(reader, &charts)?;
    Ok(WindowView {
        window,
        width,
        height,
        content,
        title_bar,
        charts,
        panels,
        active,
        hovered,
        keyboard: read_keyboard_target(reader)?,
        zone: read_zone(reader)?,
    })
}

/// Reads the active or the hovered chart of a window with `charts`: nil, or one of them.
fn read_listed_chart(
    reader: &mut Reader<'_>,
    charts: &[WindowChart],
) -> Result<Option<ChartId>, DecodeError> {
    let at = reader.at();
    let listed = read_chart_or_nil(reader)?;
    match listed {
        Some(id) if !charts.iter().any(|chart| chart.id == id) => Err(malformed(
            "the active or hovered chart: nil or one of the charts",
            at,
        )),
        listed => Ok(listed),
    }
}

/// Writes a part of a layout as `[left, top, right, bottom]`, each an `f64`.
fn write_part(writer: &mut Writer, part: LayoutPart) {
    writer.array(4);
    for edge in [part.left, part.top, part.right, part.bottom] {
        writer.f64(edge);
    }
}

/// Reads what [`write_part`] wrote, refusing an edge outside 0 to 1 and one past the edge opposite.
fn read_part(reader: &mut Reader<'_>) -> Result<LayoutPart, DecodeError> {
    const EXPECTED: &str = "a part of a layout: [left, top, right, bottom], f64s from 0 to 1, \
                            left <= right and top <= bottom";
    let at = reader.at();
    reader.fields(4, EXPECTED)?;
    let mut edge = || reader.f64(EXPECTED);
    let (left, top, right, bottom) = (edge()?, edge()?, edge()?, edge()?);
    // Also false for NaN.
    let fits = |from: f64, to: f64| 0.0 <= from && from <= to && to <= 1.0;
    if fits(left, right) && fits(top, bottom) {
        Ok(LayoutPart {
            left,
            top,
            right,
            bottom,
        })
    } else {
        Err(malformed(EXPECTED, at))
    }
}

/// Reads a zone as View writes it: `[name: str, offset: str]`.
fn read_zone(reader: &mut Reader<'_>) -> Result<ZoneLabel, DecodeError> {
    reader.fields(2, "a time zone: [name: str, offset: str]")?;
    Ok(ZoneLabel {
        name: reader.str("a time zone's name: a str")?.into(),
        offset: reader.str("a time zone's offset: a str")?.into(),
    })
}

/// Writes a readout as `[value: str, change or nil]`, with a change as `[amount: str, percent:
/// str or nil, direction, since]`.
fn write_readout(writer: &mut Writer, readout: &Readout) {
    writer.array(2);
    writer.str(&readout.value);
    let Some(change) = &readout.change else {
        writer.nil();
        return;
    };
    writer.array(4);
    writer.str(&change.amount);
    match &change.percent {
        Some(percent) => writer.str(percent),
        None => writer.nil(),
    }
    writer.uint(match change.direction {
        ChangeDirection::Up => DIRECTION_UP,
        ChangeDirection::Down => DIRECTION_DOWN,
        ChangeDirection::Flat => DIRECTION_FLAT,
    });
    writer.uint(match change.since {
        ChangeSince::Bar => SINCE_BAR,
        ChangeSince::SessionClose => SINCE_SESSION_CLOSE,
        ChangeSince::Day => SINCE_DAY,
    });
}

/// Reads what [`write_readout`] wrote.
fn read_readout(reader: &mut Reader<'_>) -> Result<Readout, DecodeError> {
    reader.fields(2, "a readout: [value: str, change or nil]")?;
    let value = reader.str("a readout's value: a str")?.into();
    if reader.nil() {
        return Ok(Readout {
            value,
            change: None,
        });
    }
    reader.fields(
        4,
        "a change: [amount: str, percent: str or nil, direction: 0 up, 1 down or 2 flat, since: \
         0 bar, 1 session close or 2 day]",
    )?;
    let amount = reader.str("a change's amount: a str")?.into();
    let percent = if reader.nil() {
        None
    } else {
        Some(reader.str("a change's percent: a str or nil")?.into())
    };
    Ok(Readout {
        value,
        change: Some(ReadoutChange {
            amount,
            percent,
            direction: read_direction(reader)?,
            since: read_since(reader)?,
        }),
    })
}

/// Reads what a change is measured from: 0 the bar before, 1 the previous session's close or
/// 2 a day before.
fn read_since(reader: &mut Reader<'_>) -> Result<ChangeSince, DecodeError> {
    const EXPECTED: &str = "what a change is since: 0 bar, 1 session close or 2 day";
    let at = reader.at();
    match reader.uint(EXPECTED)? {
        SINCE_BAR => Ok(ChangeSince::Bar),
        SINCE_SESSION_CLOSE => Ok(ChangeSince::SessionClose),
        SINCE_DAY => Ok(ChangeSince::Day),
        _ => Err(malformed(EXPECTED, at)),
    }
}

/// Reads a change's direction: 0 up, 1 down or 2 flat.
fn read_direction(reader: &mut Reader<'_>) -> Result<ChangeDirection, DecodeError> {
    const EXPECTED: &str = "a change's direction: 0 up, 1 down or 2 flat";
    let at = reader.at();
    match reader.uint(EXPECTED)? {
        DIRECTION_UP => Ok(ChangeDirection::Up),
        DIRECTION_DOWN => Ok(ChangeDirection::Down),
        DIRECTION_FLAT => Ok(ChangeDirection::Flat),
        _ => Err(malformed(EXPECTED, at)),
    }
}

fn read_window_chart(reader: &mut Reader<'_>) -> Result<WindowChart, DecodeError> {
    reader.fields(
        7,
        "a chart: [id, symbol: str, timeframe: str, link group or nil, readout or nil, source \
         or nil, part]",
    )?;
    let id = read_chart(reader)?;
    let symbol = reader.str("a symbol: a str")?.into();
    let timeframe = reader.str("a timeframe: a str")?.into();
    let link = if reader.nil() {
        None
    } else {
        Some(LinkGroup(reader.uint("a link group: an integer or nil")?))
    };
    let readout = if reader.nil() {
        None
    } else {
        Some(read_readout(reader)?)
    };
    let source = if reader.nil() {
        None
    } else {
        Some(read_source(reader)?)
    };
    Ok(WindowChart {
        id,
        symbol,
        timeframe,
        link,
        readout,
        source,
        part: read_part(reader)?,
    })
}

/// Reads a chart's source as `[name: str, connection state or nil, timeframes: [str, ...]]`.
fn read_source(reader: &mut Reader<'_>) -> Result<ChartSource, DecodeError> {
    const EXPECTED: &str = "a connection state: 0 connected, 1 connecting, 2 reconnecting, \
                            3 offline or 4 error, or nil";
    reader.fields(
        3,
        "a chart's source: [name: str, connection state or nil, timeframes: [str, ...]]",
    )?;
    let name = reader.str("a source's name: a str")?.into();
    let connection = if reader.nil() {
        None
    } else {
        let at = reader.at();
        let state = ConnectionState::from_tag(reader.uint(EXPECTED)?);
        Some(state.ok_or(malformed(EXPECTED, at))?)
    };
    let len = reader.array("a source's timeframes: an array")?;
    let mut timeframes = reader.vec_for(len);
    for _ in 0..len {
        timeframes.push(reader.str("a timeframe: a str")?.into());
    }
    Ok(ChartSource {
        name,
        connection,
        timeframes,
    })
}

/// Writes a keyboard target as `[0]` the shell, `[1, chart]` or `[2, node]`.
pub(crate) fn write_keyboard_target(writer: &mut Writer, target: KeyboardTarget) {
    match target {
        KeyboardTarget::Shell => {
            writer.array(1);
            writer.uint(TARGET_SHELL);
        }
        KeyboardTarget::Chart(chart) => {
            writer.array(2);
            writer.uint(TARGET_CHART);
            writer.uint(chart.0);
        }
        KeyboardTarget::Panel(node) => {
            writer.array(2);
            writer.uint(TARGET_PANEL);
            writer.uint(node);
        }
    }
}

/// Reads what [`write_keyboard_target`] wrote.
pub(crate) fn read_keyboard_target(reader: &mut Reader<'_>) -> Result<KeyboardTarget, DecodeError> {
    const EXPECTED: &str = "a keyboard target: [0] the shell, [1, chart] or [2, node]";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    Ok(match (reader.uint(EXPECTED)?, fields) {
        (TARGET_SHELL, 1) => KeyboardTarget::Shell,
        (TARGET_CHART, 2) => KeyboardTarget::Chart(read_chart(reader)?),
        (TARGET_PANEL, 2) => KeyboardTarget::Panel(read_node(reader)?),
        _ => return Err(malformed(EXPECTED, at)),
    })
}

/// Writes `items, text area or nil` into the caller's array.
fn write_viewed(writer: &mut Writer, viewed: &ShellViewed) {
    writer.array(viewed.items.len());
    for item in &viewed.items {
        match item {
            Item::Drawing {
                step,
                commands,
                regions,
            } => {
                writer.array(4);
                writer.uint(DRAWING);
                writer.uint((*step).into());
                write_commands(writer, commands);
                writer.array(regions.len());
                for region in regions {
                    write_rect(writer, *region);
                }
            }
            Item::Charts {
                area,
                chart,
                legend,
                header_width,
                by_chart,
            } => {
                // What isn't used is left out, so the item is as it was before it had the field,
                // which a host built then reads.
                let fields = match (header_width, by_chart.as_slice()) {
                    (None, []) => 4,
                    (Some(_), []) => 5,
                    (_, [_, ..]) => 6,
                };
                writer.array(fields);
                writer.uint(CHARTS);
                write_rect(writer, *area);
                write_chart_or_nil(writer, *chart);
                write_legend_or_nil(writer, *legend);
                if fields > 4 {
                    write_header_width_or_nil(writer, *header_width);
                }
                if fields > 5 {
                    writer.array(by_chart.len());
                    for header in by_chart {
                        writer.array(3);
                        writer.uint(header.chart.0);
                        write_legend_or_nil(writer, header.legend);
                        write_header_width_or_nil(writer, header.header_width);
                    }
                }
            }
            Item::Panel { node, area, step } => {
                writer.array(4);
                writer.uint(PANEL);
                writer.uint(*node);
                write_rect(writer, *area);
                writer.uint((*step).into());
            }
        }
    }
    write_text_area(writer, viewed.text_area);
}

fn write_legend_or_nil(writer: &mut Writer, legend: Option<Point>) {
    match legend {
        Some(origin) => write_point(writer, origin),
        None => writer.nil(),
    }
}

fn write_header_width_or_nil(writer: &mut Writer, width: Option<f32>) {
    match width {
        Some(width) => writer.f32(width),
        None => writer.nil(),
    }
}

/// Reads what [`write_viewed`] wrote, refusing items that break [`ShellViewed`]'s rules.
fn read_viewed(reader: &mut Reader<'_>) -> Result<ShellViewed, DecodeError> {
    let mut shown = Shown::default();
    let items = read_list(reader, "items: an array", |reader| {
        let at = reader.at();
        let item = read_item(reader)?;
        if shown.add(&item) {
            Ok(item)
        } else {
            Err(malformed(
                "an item that shows no chart, layout or panel twice, and no chart alone with \
                 the layout",
                at,
            ))
        }
    })?;
    Ok(ShellViewed {
        items,
        text_area: read_text_area(reader)?,
    })
}

fn read_item(reader: &mut Reader<'_>) -> Result<Item, DecodeError> {
    const EXPECTED: &str = "an item: [0, step, commands, regions], [1, area, chart or nil, \
                            legend or nil, header width or nil, headers by chart] or \
                            [2, node, area, step]";
    let at = reader.at();
    let fields = reader.array(EXPECTED)?;
    Ok(match (reader.uint(EXPECTED)?, fields) {
        (DRAWING, 4) => Item::Drawing {
            step: read_step(reader)?,
            commands: read_commands(reader)?,
            regions: read_list(reader, "regions: an array of rects", read_rect)?,
        },
        // A shell leaves out the last fields if it doesn't use them, and so does one built before
        // they were added.
        (CHARTS, 4..=6) => Item::Charts {
            area: read_rect(reader)?,
            chart: read_chart_or_nil(reader)?,
            legend: read_legend_or_nil(reader)?,
            header_width: if fields > 4 {
                read_header_width_or_nil(reader)?
            } else {
                None
            },
            by_chart: if fields > 5 {
                read_chart_headers(reader)?
            } else {
                Vec::new()
            },
        },
        (PANEL, 4) => Item::Panel {
            node: read_node(reader)?,
            area: read_rect(reader)?,
            step: read_step(reader)?,
        },
        _ => return Err(malformed(EXPECTED, at)),
    })
}

/// Reads where a Charts item puts the legend: nil, or a point whose coordinates are finite and at
/// least 0.
fn read_legend_or_nil(reader: &mut Reader<'_>) -> Result<Option<Point>, DecodeError> {
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    let origin = read_point(reader)?;
    let fits = |value: f32| value.is_finite() && value >= 0.0;
    if fits(origin.x) && fits(origin.y) {
        Ok(Some(origin))
    } else {
        Err(malformed(
            "a legend origin: nil or 2 finite f32s, each at least 0",
            at,
        ))
    }
}

/// Reads the header's width: nil, or a finite f32 of at least 0.
fn read_header_width_or_nil(reader: &mut Reader<'_>) -> Result<Option<f32>, DecodeError> {
    const EXPECTED: &str = "a header width: nil or a finite f32 of at least 0";
    if reader.nil() {
        return Ok(None);
    }
    let at = reader.at();
    let width = reader.f32(EXPECTED)?;
    if width.is_finite() && width >= 0.0 {
        Ok(Some(width))
    } else {
        Err(malformed(EXPECTED, at))
    }
}

/// Reads the headers by chart of a Charts item, refusing a chart named twice.
fn read_chart_headers(reader: &mut Reader<'_>) -> Result<Vec<ChartHeader>, DecodeError> {
    let mut named = BTreeSet::new();
    read_list(reader, "headers by chart: an array", |reader| {
        reader.fields(
            3,
            "a chart's header: [chart, legend or nil, header width or nil]",
        )?;
        let at = reader.at();
        let chart = read_chart(reader)?;
        if !named.insert(chart) {
            return Err(malformed("a chart with one header at most", at));
        }
        Ok(ChartHeader {
            chart,
            legend: read_legend_or_nil(reader)?,
            header_width: read_header_width_or_nil(reader)?,
        })
    })
}

/// What a View's items have shown so far, to refuse one shown twice. Sets, so a long list of
/// items costs the host no more than a sort.
#[derive(Default)]
struct Shown {
    layout: bool,
    charts: BTreeSet<ChartId>,
    panels: BTreeSet<u64>,
}

impl Shown {
    /// Adds what `item` shows, and returns whether it may be shown beside what came before.
    fn add(&mut self, item: &Item) -> bool {
        match *item {
            Item::Drawing { .. } => true,
            Item::Charts { chart: None, .. } => {
                let first = !self.layout && self.charts.is_empty();
                self.layout = true;
                first
            }
            Item::Charts {
                chart: Some(chart), ..
            } => !self.layout && self.charts.insert(chart),
            Item::Panel { node, .. } => self.panels.insert(node),
        }
    }
}

#[cfg(test)]
mod tests;
