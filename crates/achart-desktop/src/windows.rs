//! Several windows on one host: which windows are open, the charts each lays out, which chart
//! has the keyboard, and the crosshair and symbol that linked charts share across windows
//! (#131, ADR 0058). The windows and their charts are the graph's, so opening, moving and
//! closing them are edits the history takes back (ADR 0062, #357). The windows save into a
//! workspace and open from one (ADR 0066).

mod chart_add;
pub(crate) mod edit;
mod empty;
mod inspect;
mod older;
mod panels;
mod shell;
mod zone;

pub use inspect::{InspectedObject, InspectedSetting, InspectedToken, Inspection};
pub use panels::{PanelAnchor, PlacedPanel, Placement, Routed};
pub(crate) use shell::act_shell_call;
pub use shell::{ContextPress, HiddenPanel, ShellEffect, TimeframeRefusal, place_palette};
pub use zone::TimeZone;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use achart_abi::bus::{Crosshair, CrosshairAt, SymbolChange, TopicMessage};
use achart_abi::panel::{Cursor, Event};
use achart_chart::{ChartView, SeriesInstances, Size};
use achart_core::{AppEdit, ChartState, Graph, NodeId, Owner, Timestamp, WindowId};
use achart_draw::input::{
    Button, Input, KeyState, PointerAction, PointerEvent, TextEvent, TouchEvent, TouchPhase,
};
use achart_draw::text::Measure;
use achart_draw::theme::{ColorToken, Layer, LengthToken, Theme};
use achart_draw::{Command, Dash, Length, Paint, Point, Stroke};
use achart_host::{Bus, Chord, Listener, MAX_LAYER_BYTES};
use achart_view::{
    Area, Beside, Chart, ChartId, ChartLayout, ChartLayoutError, ChartRange, Direction, Divider,
    LayoutNode, LinkGroup, PaneId, PaneLayout, SplitId,
};
use achart_workspace::{
    MAX_WINDOW_KEY, SavedTheme, SavedWindow, ThemeScope, WindowFrame, WindowsError, check_windows,
};
use panels::{ForCharts, PanelState, Shown};
use shell::{PlainInputOutcome, hidden_marks_input};
use winit::dpi::LogicalSize;

use crate::keymap::{PrimaryModifier, ReservedAction, ReservedChords};
use crate::theme::saved::ThemeLayer;
use crate::{DesktopError, EntryError, Host, StackError, Subject, ThemeStack, TimeframeOutcome};

const DIVIDER_STROKE: Stroke = Stroke {
    color: Paint::Token(ColorToken::Border),
    width: Length::Token(LengthToken::ThinLineWidth),
    dash: Dash::SOLID,
};

/// How close to a chart divider the pointer must be to hover or grab it, in pixels.
const DIVIDER_TOLERANCE: f64 = 4.0;
/// The smallest width or height a chart keeps while dragging a divider, in pixels.
const MIN_CHART_SIZE: f64 = 40.0;

/// Names a window of [`Windows`], and the graph's window with the same id (ADR 0062).
/// [`Windows::open`] doesn't hand a key out again while the `Windows` lives, so a key of a
/// closed window never names a window it opens, until the keys reach [`MAX_WINDOW_KEY`].
/// [`Windows::restore`] gives each window the key it was saved with, which may be the key of a
/// window closed before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowKey(pub u64);

/// A chart [`Windows::open`] and [`Windows::split`] add: what it draws, its state in a layout,
/// and what the graph keeps of it.
#[derive(Clone, Debug)]
pub struct NewChart {
    /// What it draws.
    pub view: ChartView,
    /// Its range, panes and link group.
    pub chart: Chart,
    /// What it shows, such as a ticker, which the graph keeps (ADR 0062).
    pub symbol: String,
    /// The timeframe it shows, which the graph keeps.
    pub timeframe: String,
}

/// A chart whose symbol changed because a chart linked to it changed its symbol, with the
/// symbol it had. The app builds the chart's sources again for its new symbol.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolChanged {
    /// The window the chart is in.
    pub window: WindowKey,
    /// The chart.
    pub chart: ChartId,
    /// Its symbol before the change.
    pub old: String,
}

/// A plugin symbol waiting for the app to resolve sources for its linked charts.
/// Drop it to cancel, or pass it to [`Windows::accept_symbol`] after the lookup.
#[derive(Debug)]
pub struct SymbolRequest {
    group: LinkGroup,
    symbol: String,
    charts: Vec<(WindowKey, ChartId)>,
}

impl SymbolRequest {
    /// The link group the plugin addressed.
    #[must_use]
    pub fn group(&self) -> LinkGroup {
        self.group
    }

    /// The symbol the plugin requested.
    #[must_use]
    pub fn symbol(&self) -> &str {
        &self.symbol
    }

    /// All charts in the group at delivery, in window and layout order.
    #[must_use]
    pub fn charts(&self) -> &[(WindowKey, ChartId)] {
        &self.charts
    }
}

/// Why a window couldn't be changed. The windows and the graph are left as they were.
#[derive(Clone, Debug, PartialEq)]
pub enum WindowError {
    /// No window is open with this key.
    NoSuchWindow(WindowKey),
    /// A chart or panel moves between two windows, and this is both.
    SameWindow(WindowKey),
    /// The window's layout refused the edit, or has no such chart.
    Layout(ChartLayoutError),
    /// The saved windows break a rule of [`check_windows`], or don't fit the graph as
    /// [`check_workspace`](achart_workspace::check_workspace) says.
    Saved(WindowsError),
    /// The host refused the graph's edit of a window or a chart.
    Edit(StackError),
    /// The host couldn't load the chart's source in another timeframe.
    Source(Box<EntryError>),
    /// The window has no panel with this node.
    NoSuchPanel(NodeId),
    /// The graph's theme layer for this window or chart is from a newer version or doesn't
    /// read, so an edit would lose it. Setting a layer that sets nothing still removes it.
    Unwritable(ThemeScope),
}

impl fmt::Display for WindowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchWindow(WindowKey(key)) => write!(f, "no window {key} is open"),
            Self::SameWindow(WindowKey(key)) => {
                write!(f, "window {key} is where the chart is already")
            }
            Self::Layout(error) => write!(f, "{error}"),
            Self::Saved(error) => write!(f, "{error}"),
            Self::Edit(error) => write!(f, "{error}"),
            Self::Source(error) => write!(f, "{error}"),
            Self::NoSuchPanel(node) => write!(f, "the window has no panel with {node}"),
            Self::Unwritable(scope) => write!(
                f,
                "the theme layer of {scope} is from a newer version or doesn't read, so an \
                 edit would lose it"
            ),
        }
    }
}

impl std::error::Error for WindowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Layout(error) => Some(error),
            Self::Saved(error) => Some(error),
            Self::Edit(error) => Some(error),
            Self::Source(error) => Some(error.as_ref()),
            Self::NoSuchWindow(_)
            | Self::SameWindow(_)
            | Self::NoSuchPanel(_)
            | Self::Unwritable(_) => None,
        }
    }
}

impl From<ChartLayoutError> for WindowError {
    fn from(error: ChartLayoutError) -> Self {
        Self::Layout(error)
    }
}

impl From<StackError> for WindowError {
    fn from(error: StackError) -> Self {
        Self::Edit(error)
    }
}

/// The windows of an app on one [`Host`]: each lays out its charts in a [`ChartLayout`] and
/// draws them from the one graph, so a second window showing the same data costs no second
/// source or plugin.
///
/// The windows and their charts are the graph's (ADR 0062): a window's key is the id of its
/// window in the graph, and each chart of its layout is the graph's chart with that id, which
/// keeps its symbol and timeframe. Opening, splitting, moving and closing them make the graph's
/// edits, in one undo group with an app edit of the layouts they change (ADR 0065, ADR 0066), so
/// one undo takes back both. After an [undo](Host::undo) or a [redo](Host::redo), the app hands
/// the step's app edits to [`walked`](Self::walked), which lays the windows out again.
///
/// Each window keeps its own charts, with their ranges, and its own focus: keys go to the
/// chart last clicked in that window, the pointer and the wheel to the chart under them.
/// [`focused`](Self::focused) says which window has the keyboard.
///
/// Charts in one [`LinkGroup`] follow each other's crosshair and symbol in every window. In
/// the window where the pointer moves, the other charts of its group follow directly, and the
/// crosshair goes out on the bus as a [`Crosshair`] on `crosshair.1` (ADR 0052), which
/// [`receive`](Self::receive) applies to the other windows. A symbol set on a chart is set on
/// every chart of its group in every window, in one undo group, and goes out on `symbol.1` for
/// plugins; [`receive`](Self::receive) applies the symbols plugins publish. Each window
/// publishes as `window:<key>`.
///
/// A window and each of its charts may have a theme layer of its own, which lies on the app's
/// [`ThemeStack`], the window's under the chart's (ADR 0060). [`set_theme`](Self::set_theme) gives
/// the stack, [`theme`](Self::theme) the window's theme for its renderer, and
/// [`draw`](Self::draw) draws a chart with a layer of its own in its own theme. The theme layers
/// are the graph's settings layers under [`ThemeScope::key`] (ADR 0066, #458), so setting one is
/// an edit the history takes back, closing a chart or a window takes its layer, and undoing the
/// close brings it back.
///
/// [`saved`](Self::saved) gives the windows' layouts for a workspace, and
/// [`restore`](Self::restore) opens them again.
#[derive(Debug)]
pub struct Windows {
    open: BTreeMap<WindowKey, ChartWindow>,
    /// The key the next window gets: above every key handed out.
    next_key: u64,
    /// The window with the keyboard, if any of them has it.
    focused: Option<WindowKey>,
    bus: Bus,
    crosshairs: Listener,
    symbols: Listener,
    /// The theme the windows' and charts' layers lie on, once the app gives one.
    stack: Option<ThemeStack>,
    /// The panes of a chart the shell makes.
    new_chart_panes: PaneLayout,
    /// The panes that went when the windows were laid out again, until the host's drawings forget
    /// them at the next input or draw.
    gone_panes: BTreeSet<(ChartId, PaneId)>,
    /// Actions the shell asked the app to perform during host calls, until the app takes them.
    effects: Vec<ShellEffect>,
    /// Chords the host intercepts before any shell receives key input (ADR 0064).
    reserved_chords: ReservedChords,
    /// Primary modifier used when resolving [`reserved_chords`](Self::reserved_chords).
    primary: PrimaryModifier,
    /// Shell generation temporarily hidden behind the plain-window escape hatch, if active.
    escape_generation: Option<u64>,
    /// The time zone the charts show times in and the shell's View names.
    zone: TimeZone,
    /// The range charts start on, set by [`set_starting_range`](Self::set_starting_range).
    starting_range: ChartRange,
    /// The symbol and timeframe each open chart's range was picked for, once a draw or an input
    /// saw them.
    labels: BTreeMap<ChartId, Label>,
}

/// What a chart shows, as the graph labels it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Label {
    symbol: String,
    timeframe: String,
}

/// An active drag of one of a window's chart dividers, recorded as one app edit on release.
#[derive(Clone, Debug)]
struct DividerDrag {
    divider: Divider,
    direction: Direction,
    /// Where the primary press began the drag.
    start: Point,
    /// The window's layout before the drag began.
    before: ChartLayout,
}

/// One window's charts: their layout and what each draws.
#[derive(Clone, Debug)]
pub struct ChartWindow {
    // Invariant: `views` has a view for each chart of `layout` and no other, `layout_focus` and
    // `hovered` name charts of `layout`, and `layout_focus` is `None` only without a layout.
    /// Where the charts are, and the range, panes and link group of each, or `None` once the
    /// last chart of a window with panels moved out (ADR 0062).
    layout: Option<ChartLayout>,
    /// What each chart plots, and its pointer.
    views: BTreeMap<ChartId, ChartView>,
    /// The chart keys go to while the window shows its whole layout. [`focus`](Self::focus) says
    /// which one they go to now.
    layout_focus: Option<ChartId>,
    /// The chart under the pointer, while the pointer is over the window.
    hovered: Option<ChartId>,
    /// The panels: the nodes the graph's owners put in the window, as of the last time the
    /// windows read the graph (#309).
    panels: Vec<NodeId>,
    /// The window's theme layer as the graph held it when the windows last read it, which may
    /// set nothing.
    theme: ThemeLayer,
    /// The theme layers of the charts of `layout` that have one, read with `theme`.
    chart_themes: BTreeMap<ChartId, ThemeLayer>,
    /// The themes resolved from the stack and the layers, which change only when they do.
    themed: Themed,
    /// Where its panels are, and which has the keyboard and the pointer (ADR 0063).
    panel_state: PanelState,
    /// Active drag of a divider between two charts in `layout`, if any.
    divider_drag: Option<DividerDrag>,
    /// Where the window is on screen and how large, as the event loop last said (#334).
    frame: WindowFrame,
}

/// A window's themes, resolved from the app's [`ThemeStack`] and the window's layers.
#[derive(Clone, Debug, Default)]
struct Themed {
    /// The window's, if its layer sets something.
    window: Option<Theme>,
    /// Each chart's with a layer of its own, the window's layer under it.
    charts: BTreeMap<ChartId, Theme>,
}

impl ChartWindow {
    /// The window's layout, with each chart's range, panes and link group, or `None` if the
    /// window holds only panels.
    #[must_use]
    pub fn layout(&self) -> Option<&ChartLayout> {
        self.layout.as_ref()
    }

    /// What the chart `chart` draws.
    #[must_use]
    pub fn view(&self, chart: ChartId) -> Option<&ChartView> {
        self.views.get(&chart)
    }

    /// The chart that keys and commands go to: the one last clicked, or the first chart. A chart
    /// shown alone is always the one, and stays it once the others are back. A hidden chart is it
    /// only from the moment the shell gives it the keyboard until the shell's next View. `None` if
    /// the window holds no chart or shows none, as while a panel fills it.
    #[must_use]
    pub fn focus(&self) -> Option<ChartId> {
        if let Some(asked) = self.panel_state.shell.asked {
            return Some(asked);
        }
        match self.shown()? {
            Shown::Layout => self.layout_focus,
            Shown::Alone(chart) => self.chart(chart).map(|_| chart),
        }
    }

    /// The window's panels, by node id: the nodes the graph's owners put in it.
    #[must_use]
    pub fn panels(&self) -> &[NodeId] {
        &self.panels
    }

    /// The window's theme layer, which may set nothing.
    #[must_use]
    pub const fn theme(&self) -> &Layer {
        &self.theme.layer
    }

    /// The theme layer of the chart `chart`, if it has one.
    #[must_use]
    pub fn chart_theme(&self, chart: ChartId) -> Option<&Layer> {
        self.chart_themes.get(&chart).map(|theme| &theme.layer)
    }

    /// Where the window is on screen and how large, as the event loop last reported it through
    /// [`Windows::set_frame`], or as the workspace saved it. [`WindowFrame::NONE`] until either.
    #[must_use]
    pub const fn window_frame(&self) -> WindowFrame {
        self.frame
    }

    /// A window of `layout`'s charts, drawing `views`, which hold a view for each of them, and
    /// of the panels `panels`.
    fn new(
        layout: Option<ChartLayout>,
        views: BTreeMap<ChartId, ChartView>,
        panels: Vec<NodeId>,
    ) -> Self {
        let layout_focus = layout.as_ref().map(first_chart);
        Self {
            layout,
            views,
            layout_focus,
            hovered: None,
            panels,
            theme: ThemeLayer::new(WINDOW_LAYER),
            chart_themes: BTreeMap::new(),
            themed: Themed::default(),
            panel_state: PanelState::default(),
            divider_drag: None,
            frame: WindowFrame::NONE,
        }
    }

    /// Reads the theme layers of the window `key` and of its layout's charts from `graph`, and
    /// resolves its themes again on `stack`. A layer this engine can't read draws as one that
    /// sets nothing.
    fn read_themes(&mut self, key: WindowKey, graph: &Graph, stack: Option<&ThemeStack>) {
        let read = |scope: ThemeScope, name| {
            graph
                .layer(&scope.key())
                .and_then(|layer| SavedTheme::from_layer(layer, scope))
                .map_or_else(
                    || ThemeLayer::new(name),
                    |saved| ThemeLayer::read(name, &saved),
                )
        };
        self.theme = read(ThemeScope::Window(WindowId(key.0)), WINDOW_LAYER);
        self.chart_themes = self
            .views
            .keys()
            .map(|&chart| (chart, read(ThemeScope::Chart(chart), CHART_LAYER)))
            .filter(|(_, theme)| !theme.is_empty())
            .collect();
        self.retheme(stack);
    }

    /// Resolves the window's themes again from `stack` and its layers, or forgets them without a
    /// stack.
    fn retheme(&mut self, stack: Option<&ThemeStack>) {
        self.themed = Themed::default();
        let Some(stack) = stack else {
            return;
        };
        let window = &self.theme.layer;
        let window = (!window.is_empty()).then_some(window);
        if let Some(layer) = window {
            self.themed.window = Some(stack.with(vec![layer.clone()]));
        }
        for (&chart, theme) in &self.chart_themes {
            if theme.layer.is_empty() {
                continue;
            }
            // Each chart's stack gets its own copy of the window's layer on purpose: a theme
            // owns its layers, and a window has a few charts, so sharing isn't worth the
            // complexity.
            let layers = window.into_iter().chain([&theme.layer]).cloned().collect();
            self.themed.charts.insert(chart, stack.with(layers));
        }
    }

    /// The chart `chart`'s range, panes and link group.
    fn chart(&self, chart: ChartId) -> Option<&Chart> {
        self.layout.as_ref()?.chart(chart)
    }

    pub(crate) fn export_theme<'a>(&'a self, id: ChartId, fallback: &'a Theme) -> &'a Theme {
        self.themed
            .charts
            .get(&id)
            .or(self.themed.window.as_ref())
            .unwrap_or(fallback)
    }

    /// The area of each chart shown in a window of `size`: those of the layout, or the one
    /// chart shown alone. Empty if the shell's items hide the charts.
    fn chart_areas(&self, size: LogicalSize<u32>) -> Vec<(ChartId, Area)> {
        let (Some(layout), Some((area, shown))) = (self.layout.as_ref(), self.charts_shown(size))
        else {
            return Vec::new();
        };
        match shown {
            Shown::Alone(chart) if layout.chart(chart).is_some() => vec![(chart, area)],
            Shown::Alone(_) => Vec::new(),
            Shown::Layout => layout.areas(area),
        }
    }

    /// The line on each divider between the charts in a window of `size`, as one command drawn
    /// over them, or `None` if no two charts are shown, as when one is shown alone.
    fn dividers(&self, size: LogicalSize<u32>) -> Option<Command> {
        // A chart shown alone has no dividers.
        let (Some(layout), Some((whole, Shown::Layout))) =
            (self.layout.as_ref(), self.charts_shown(size))
        else {
            return None;
        };
        let lines: Vec<[Point; 2]> = layout
            .dividers(whole)
            .into_iter()
            .map(|(_, line)| divider_line(line))
            .collect();
        (!lines.is_empty()).then_some(Command::Segments {
            stroke: DIVIDER_STROKE,
            segments: lines,
        })
    }

    /// The chart's area in a window of `size`, if the chart is shown.
    fn area(&self, chart: ChartId, size: LogicalSize<u32>) -> Option<Area> {
        self.chart_areas(size)
            .into_iter()
            .find(|&(id, _)| id == chart)
            .map(|(_, area)| area)
    }

    /// Takes the chart `chart` out of the layout, with its view and its theme layer. Taking the
    /// last chart leaves no layout.
    fn take(&mut self, chart: ChartId) -> Result<(Chart, ChartView), WindowError> {
        let missing = ChartLayoutError::NoSuchChart(chart);
        let view = self.views.get(&chart).cloned().ok_or(missing)?;
        let state = without(&mut self.layout, chart)?;
        self.views.remove(&chart);
        self.chart_themes.remove(&chart);
        self.divider_drag = None;
        self.settle();
        Ok((state, view))
    }

    /// Puts the graph's chart `id`, with `chart` as its state, into the window, beside a chart
    /// as `beside` says, or as its only chart if it has none.
    fn put(
        &mut self,
        id: ChartId,
        chart: Chart,
        view: ChartView,
        beside: Beside,
    ) -> Result<(), WindowError> {
        with(&mut self.layout, id, chart, beside)?;
        self.views.insert(id, view);
        self.divider_drag = None;
        self.settle();
        Ok(())
    }

    /// Points the focus and the pointer at charts the layout has: the focus at the first chart if
    /// its chart went, and the pointer at none if its chart went.
    fn settle(&mut self) {
        let has = |chart: Option<ChartId>| {
            chart.is_some_and(|chart| {
                self.layout
                    .as_ref()
                    .is_some_and(|l| l.chart(chart).is_some())
            })
        };
        if !has(self.layout_focus) {
            self.layout_focus = self.layout.as_ref().map(first_chart);
        }
        if !has(self.panel_state.shell.asked) {
            self.panel_state.shell.asked = None;
        }
        if !has(self.hovered) {
            self.hovered = None;
        }
        if !has(self.panel_state.shell.hovered) {
            self.panel_state.shell.hovered = None;
        }
        if !has(self.panel_state.shell.context.map(|press| press.chart)) {
            self.panel_state.shell.context = None;
            self.panel_state.shell.context_area = None;
        }
    }

    /// Takes the pointer off the chart `chart` if it rests there, as when the chart leaves the
    /// window, so the charts linked to it here stop following it. Returns its link group, so
    /// the charts of the group in other windows can stop too.
    fn let_go(&mut self, chart: ChartId) -> Option<LinkGroup> {
        if self.hovered != Some(chart) {
            return None;
        }
        self.hovered = None;
        follow_in_window(self, chart, None);
        self.chart(chart).and_then(|state| state.link)
    }

    /// The time of the crosshair under the pointer on the chart `chart`, drawn in `area`.
    fn crosshair_time(
        &self,
        graph: &Graph,
        chart: ChartId,
        area: Area,
    ) -> Result<Option<Timestamp>, DesktopError> {
        match (self.views.get(&chart), self.chart(chart)) {
            (Some(view), Some(state)) => view
                .crosshair_time(graph, (chart, state), area)
                .map_err(DesktopError::from),
            (None, _) | (_, None) => Ok(None),
        }
    }

    /// The chart under `point` in a window of `size`, with its area.
    fn chart_at(&self, point: Point, size: LogicalSize<u32>) -> Option<(ChartId, Area)> {
        let (x, y) = (f64::from(point.x), f64::from(point.y));
        let (whole, shown) = self.charts_shown(size)?;
        let id = match shown {
            Shown::Alone(chart) => {
                let inside = x >= whole.x.min()
                    && x < whole.x.max()
                    && y >= whole.y.min()
                    && y < whole.y.max();
                inside.then_some(chart)?
            }
            Shown::Layout => self.layout.as_ref()?.chart_at(x, y, whole)?,
        };
        Some((id, self.area(id, size)?))
    }
}

/// `layout` without the chart `chart`, which it returns. Taking the last chart leaves no layout,
/// which [`ChartLayout::remove`] refuses.
fn without(layout: &mut Option<ChartLayout>, chart: ChartId) -> Result<Chart, ChartLayoutError> {
    let missing = ChartLayoutError::NoSuchChart(chart);
    let charts = layout.as_mut().ok_or(missing)?;
    if charts.charts().len() == 1 {
        let state = charts.chart(chart).cloned().ok_or(missing)?;
        *layout = None;
        return Ok(state);
    }
    charts.remove(chart)
}

/// `layout` with the graph's chart `id` beside a chart as `beside` says, or as its only chart if
/// it has none.
fn with(
    layout: &mut Option<ChartLayout>,
    id: ChartId,
    chart: Chart,
    beside: Beside,
) -> Result<(), ChartLayoutError> {
    if let Some(charts) = layout {
        return charts.split(beside, id, chart);
    }
    *layout = Some(ChartLayout::single(id, chart));
    Ok(())
}

/// The name of a window's theme layer, as `Theme::source` shows it.
const WINDOW_LAYER: &str = "This window";
/// The name of a chart's theme layer, as `Theme::source` shows it.
const CHART_LAYER: &str = "This chart";

impl Windows {
    /// No windows yet, sharing crosshairs and symbols on `bus`, which is the host's.
    #[must_use]
    pub fn new(bus: &Bus) -> Self {
        Self {
            open: BTreeMap::new(),
            next_key: 0,
            focused: None,
            bus: bus.clone(),
            crosshairs: bus.listen(Crosshair::TOPIC),
            symbols: bus.listen(SymbolChange::TOPIC),
            stack: None,
            new_chart_panes: PaneLayout::default(),
            gone_panes: BTreeSet::new(),
            effects: Vec::new(),
            reserved_chords: ReservedChords::default(),
            primary: PrimaryModifier::of_this_platform(),
            escape_generation: None,
            zone: TimeZone::utc(),
            starting_range: ChartRange::All,
            labels: BTreeMap::new(),
        }
    }

    /// Sets the host-reserved chords intercepted before any shell sees key input (ADR 0064).
    pub fn set_reserved_chords(&mut self, chords: ReservedChords) {
        self.reserved_chords = chords;
    }

    /// The host-reserved chords currently configured.
    #[must_use]
    pub const fn reserved_chords(&self) -> &ReservedChords {
        &self.reserved_chords
    }

    /// Replaces the chord that opens the plain window with its `Shells` menu open (default
    /// `Ctrl+Shift+F12`, ADR 0064).
    pub fn set_shell_chord(&mut self, chord: Chord) {
        self.reserved_chords.shells = chord;
    }

    /// Sets the primary modifier used when resolving `primary` in host-reserved chords.
    pub fn set_primary_modifier(&mut self, primary: PrimaryModifier) {
        self.primary = primary;
    }

    /// Takes the [`ShellEffect`]s recorded by shell host calls, the plain window, or
    /// host-reserved chords since the last call, in order.
    pub fn take_shell_effects(&mut self) -> Vec<ShellEffect> {
        std::mem::take(&mut self.effects)
    }

    /// An empty placeholder on a private bus (leaving the real bus untouched), used while the
    /// real `Windows` is temporarily moved into [`Host`]'s shell bridge during a WASM call.
    pub(crate) fn placeholder() -> Self {
        let bus = Bus::new();
        Self {
            open: BTreeMap::new(),
            next_key: 0,
            focused: None,
            crosshairs: bus.listen(Crosshair::TOPIC),
            symbols: bus.listen(SymbolChange::TOPIC),
            bus,
            stack: None,
            new_chart_panes: PaneLayout::default(),
            gone_panes: BTreeSet::new(),
            effects: Vec::new(),
            reserved_chords: ReservedChords::default(),
            primary: PrimaryModifier::of_this_platform(),
            escape_generation: None,
            zone: TimeZone::utc(),
            starting_range: ChartRange::All,
            labels: BTreeMap::new(),
        }
    }

    /// An independent view for an export, including charts hidden by the shell.
    pub(crate) fn export_view(
        &self,
        key: WindowKey,
        id: ChartId,
    ) -> Option<(ChartView, &Chart, Option<Area>)> {
        let window = self.window(key)?;
        let (mut view, area) = window.view(id)?.snapshot();
        // The legend stays where it is on screen, but the picture has no header above it.
        let (origin, _) = window.legend_place(id);
        view.set_legend_origin(origin);
        view.set_header_width(None);
        let _changed = view.set_zone(self.zone.offsets.clone());
        Some((view, window.chart(id)?, area))
    }

    /// The open window holding `chart`, if any.
    pub(crate) fn chart_window(&self, chart: ChartId) -> Option<WindowKey> {
        self.open
            .iter()
            .find(|(_, window)| window.views.contains_key(&chart))
            .map(|(&key, _)| key)
    }

    /// The open window holding panel `node`, if any.
    pub(crate) fn panel_window(&self, node: NodeId) -> Option<WindowKey> {
        self.open
            .iter()
            .find(|(_, window)| window.panels.contains(&node))
            .map(|(&key, _)| key)
    }

    /// Puts the windows' and charts' theme layers on `stack` from now on, as when the app
    /// builds its theme again. Until the first call, they're kept but not drawn.
    pub fn set_theme(&mut self, stack: ThemeStack) {
        let stack = self.stack.insert(stack);
        for window in self.open.values_mut() {
            window.retheme(Some(stack));
        }
    }

    /// The theme the window `key` draws with: the app's [`ThemeStack`] with the window's layer
    /// on top, for [`MultiWindowApp::window_theme`](crate::MultiWindowApp::window_theme).
    /// `None` if the window isn't open, its layer sets nothing, or no stack was
    /// [set](Self::set_theme), in which case it draws with the app's theme.
    #[must_use]
    pub fn theme(&self, key: WindowKey) -> Option<&Theme> {
        self.open.get(&key)?.themed.window.as_ref()
    }

    pub(crate) fn chart_themes(&self) -> impl Iterator<Item = &Theme> + Clone {
        self.open
            .values()
            .flat_map(|window| window.themed.charts.values())
    }

    /// Sets the window `key`'s theme layer, which lies under its charts'. The graph keeps it as
    /// a settings layer (ADR 0066), so the edit is a step the history takes back. The layer is
    /// named "This window" whatever its name, so [`Theme::source`] names it the same before and
    /// after a save. A layer that sets nothing takes the window's away, with any value its saved
    /// form held that this engine couldn't read; otherwise those stay for the next save.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, [`WindowError::Unwritable`] if
    /// the graph's layer for it doesn't read and `layer` sets something, and
    /// [`WindowError::Edit`] if the graph refuses the layer. Nothing changes then.
    pub fn set_window_theme(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        layer: Layer,
    ) -> Result<(), WindowError> {
        self.set_layer(host, key, ThemeScope::Window(WindowId(key.0)), layer)
    }

    /// Sets the theme layer of the chart `chart` in the window `key`, named "This chart", as
    /// [`set_window_theme`](Self::set_window_theme) sets a window's. A layer that sets nothing
    /// takes the chart's away.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, [`WindowError::Layout`] if it
    /// has no such chart, and the errors of [`set_window_theme`](Self::set_window_theme).
    pub fn set_chart_theme(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        chart: ChartId,
        layer: Layer,
    ) -> Result<(), WindowError> {
        let window = self.open.get(&key).ok_or(WindowError::NoSuchWindow(key))?;
        if window.chart(chart).is_none() {
            return Err(ChartLayoutError::NoSuchChart(chart).into());
        }
        self.set_layer(host, key, ThemeScope::Chart(chart), layer)
    }

    /// Replaces the theme layer of `scope`, the open window `key` or a chart of it, with `layer`
    /// in the graph, and reads the window's layers again.
    fn set_layer(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        scope: ThemeScope,
        layer: Layer,
    ) -> Result<(), WindowError> {
        let window = self
            .open
            .get_mut(&key)
            .ok_or(WindowError::NoSuchWindow(key))?;
        let mut old = match scope {
            ThemeScope::Window(_) => window.theme.clone(),
            ThemeScope::Chart(chart) => window
                .chart_themes
                .get(&chart)
                .cloned()
                .unwrap_or_else(|| ThemeLayer::new(CHART_LAYER)),
        };
        let graph = host.graph_mut();
        let layer_key = scope.key();
        let unreadable = graph
            .layer(&layer_key)
            .is_some_and(|saved| SavedTheme::from_layer(saved, scope).is_none());
        old.set(layer);
        if old.is_empty() {
            let _removed = graph.remove_layer(&layer_key);
        } else if unreadable {
            return Err(WindowError::Unwritable(scope));
        } else {
            let saved = old
                .saved()
                .layer(scope)
                .map_err(|_too_large| StackError::Unencodable)?;
            let len = saved.values.len();
            if len > MAX_LAYER_BYTES {
                return Err(StackError::TooLarge { len }.into());
            }
            graph
                .set_layer(layer_key, saved)
                .map_err(StackError::Layer)?;
        }
        window.read_themes(key, graph, self.stack.as_ref());
        Ok(())
    }

    /// Opens a window of the chart `new`, and returns its key and the chart's id. The graph gets
    /// a window with the key as its id and a chart in it showing `new`'s symbol and timeframe, in
    /// one undo group with the window's layout. `new.chart` holds the range its view draws and
    /// the link group.
    ///
    /// Keys count up from 0, or from above the highest key restored, and skip the keys of the
    /// graph's windows. A workspace saves keys below [`MAX_WINDOW_KEY`], 2^53, which counting
    /// takes 285 million years to reach at a window a second. A hand-edited workspace can restore
    /// a key just below it, so from there `open` takes the lowest key no window has, and a save
    /// never refuses a key `open` gave.
    ///
    /// # Errors
    ///
    /// [`WindowError::Edit`] if the graph has handed out every chart id below 2^53. Nothing
    /// changes then.
    pub fn open(
        &mut self,
        host: &mut Host,
        new: NewChart,
    ) -> Result<(WindowKey, ChartId), WindowError> {
        let key = self.free_key(host.graph());
        let window = WindowId(key.0);
        let graph = host.graph_mut();
        graph.begin_group();
        // `free_key` gives a key the graph has no window for, below the bound.
        let _added = graph.add_window(window);
        let state = ChartState {
            symbol: new.symbol,
            timeframe: new.timeframe,
            window,
        };
        let chart = match graph.add_chart(state) {
            Ok(chart) => chart,
            Err(error) => return Err(abandon(host, StackError::Chart(error).into())),
        };
        let layout = ChartLayout::single(chart, new.chart);
        record(graph, &[Relaid::new(key, None, Some(&layout))]);
        graph.end_group();
        let views = BTreeMap::from([(chart, new.view)]);
        let mut opened = ChartWindow::new(Some(layout), views, Vec::new());
        opened.read_themes(key, graph, self.stack.as_ref());
        self.open.insert(key, opened);
        Ok((key, chart))
    }

    /// Puts the chart `new` into the window `key` beside a chart there as `beside` says, or as its
    /// only chart in a window of panels alone, and returns its id. The graph gets the chart,
    /// showing `new`'s symbol and timeframe, in one undo group with the window's new layout.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, [`WindowError::Layout`] if the
    /// layout refuses the split, as when the chart beside isn't in it or it would be too deep,
    /// and [`WindowError::Edit`] if the graph refuses the chart. Nothing changes then.
    pub fn split(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        beside: Beside,
        new: NewChart,
    ) -> Result<ChartId, WindowError> {
        let window = self.open.get(&key).ok_or(WindowError::NoSuchWindow(key))?;
        let before = window.layout.clone();
        // The graph hands out the chart's id, so the layout splits after the graph adds the
        // chart, and a refused split takes the add back.
        let graph = host.graph_mut();
        graph.begin_group();
        let state = ChartState {
            symbol: new.symbol,
            timeframe: new.timeframe,
            window: WindowId(key.0),
        };
        let chart = match graph.add_chart(state) {
            Ok(chart) => chart,
            Err(error) => return Err(abandon(host, StackError::Chart(error).into())),
        };
        let mut window = window.clone();
        if let Err(error) = window.put(chart, new.chart, new.view, beside) {
            return Err(abandon(host, error));
        }
        record(graph, &[Relaid::new(key, before, window.layout.as_ref())]);
        graph.end_group();
        window.read_themes(key, graph, self.stack.as_ref());
        self.open.insert(key, window);
        Ok(chart)
    }

    /// Closes the chart `chart` of the window `key`: the graph removes it, with the nodes and
    /// series it owns and its layers, in one undo group with the window's new layout. A node that
    /// another chart still draws passes to that chart with the settings it has
    /// ([`Graph::remove_chart`]). The chart beside it takes its place. If it was the window's last
    /// chart and the window holds no panel, the window closes in the same group, and its key is
    /// returned.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, and [`WindowError::Layout`] if it
    /// has no such chart. Nothing changes then.
    pub fn close_chart(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        chart: ChartId,
    ) -> Result<Option<WindowKey>, WindowError> {
        let window = self.open.get(&key).ok_or(WindowError::NoSuchWindow(key))?;
        let before = window.layout.clone();
        let mut window = window.clone();
        let left = window.let_go(chart);
        window.take(chart)?;
        let id = WindowId(key.0);
        host.graph_mut().begin_group();
        let _removed = host.edit_keeping_settings(|graph| graph.remove_chart(chart));
        let graph = host.graph_mut();
        if holds_nothing(graph, id) {
            graph.remove_window(id);
        }
        record(graph, &[Relaid::new(key, before, window.layout.as_ref())]);
        graph.end_group();
        publish_crosshair(&self.bus, key, left, None);
        if graph.has_window(id) {
            window.read_themes(key, graph, self.stack.as_ref());
            self.open.insert(key, window);
            Ok(None)
        } else {
            self.remove(key);
            Ok(Some(key))
        }
    }

    /// The key for the next window: the next one counting up that the graph has no window for
    /// while it is below [`MAX_WINDOW_KEY`], and then the lowest key no window has.
    ///
    /// At most `taken` keys are taken, the graph's windows and the open ones, so of any
    /// `taken + 1` keys one is free: each search looks at no more than that many.
    fn free_key(&mut self, graph: &Graph) -> WindowKey {
        let is_taken =
            |key: u64| graph.has_window(WindowId(key)) || self.open.contains_key(&WindowKey(key));
        let taken = graph.windows().count().saturating_add(self.open.len());
        let tries = u64::try_from(taken).unwrap_or(u64::MAX).saturating_add(1);
        let end = self.next_key.saturating_add(tries).min(MAX_WINDOW_KEY);
        if let Some(key) = (self.next_key..end).find(|&key| !is_taken(key)) {
            self.next_key = key.saturating_add(1);
            return WindowKey(key);
        }
        // The count reached the bound, so a key below the taken ones' count is free.
        self.next_key = MAX_WINDOW_KEY;
        WindowKey((0..tries).find(|&key| !is_taken(key)).unwrap_or(0))
    }

    /// Each window's key, layout, panels and frame, in the order of their keys, for
    /// [`Host::save_workspace`]. Their theme layers are in the graph.
    ///
    /// A layout holds each chart's range, panes and link group; the graph holds its symbol.
    /// A chart that follows the newest rows keeps its range as it is while rows come in. What this
    /// gives changes with a pan, a zoom, Home, [`set_range`](Self::set_range), a new symbol or
    /// timeframe on a chart that then goes to the [starting range](Self::set_starting_range), a
    /// layout edit, or the window moving or changing size ([`set_frame`](Self::set_frame)); never
    /// with the pointer, the crosshair or new rows.
    ///
    /// To tell whether the windows changed since a save, keep what this gave then and compare it
    /// with what it gives now, with the graph's [revision](Graph::revision) for the rest: a chart
    /// is a range and a few panes, so a handful of windows is a few kilobytes at most, however
    /// large the graph and its data grow (ADR 0066).
    #[must_use]
    pub fn saved(&self) -> Vec<SavedWindow> {
        self.open
            .iter()
            .map(|(key, window)| SavedWindow {
                key: key.0,
                layout: window.layout.clone(),
                panels: window.panels.clone(),
                frame: window.frame,
            })
            .collect()
    }

    /// Closes every window and opens `windows` in their place, as
    /// [`Host::open_workspace`](crate::Host::open_workspace) gives them, each with its saved
    /// key, layout and frame and the theme layers `graph` holds for it and its charts, and a
    /// window of panels alone for each of `graph`'s windows that owns a node and isn't among them
    /// (ADR 0066). `view` gives what each chart plots, from its window's key, its id and its
    /// state. No window has the keyboard until the event loop says which does. Panels don't open
    /// yet: each window keeps the ids of its panels for [`saved`](Self::saved) to give back
    /// (#309).
    ///
    /// Windows opened later get keys above every saved one. The event loop asks for a window's
    /// frame only when it opens the window, so one open under a saved key before the restore
    /// stays where it is until the user moves it.
    ///
    /// # Errors
    ///
    /// [`WindowError::Saved`] if the windows break a rule of [`check_windows`], as reading a
    /// workspace checks, or a key isn't a window of `graph` or a chart of a layout isn't
    /// `graph`'s chart in that window. The windows are left as they were.
    pub fn restore(
        &mut self,
        host: &Host,
        windows: &[SavedWindow],
        mut view: impl FnMut(WindowKey, ChartId, &Chart) -> ChartView,
    ) -> Result<(), WindowError> {
        let graph = host.graph();
        check_windows(windows).map_err(WindowError::Saved)?;
        fits_graph(graph, windows).map_err(WindowError::Saved)?;
        let panels = self.open.values().flat_map(|window| &window.panels);
        panels.for_each(|&panel| host.end_panel_presses(panel));
        for key in self.keys() {
            self.close_view(key);
        }
        // The new windows' charts may have the ids of the old ones'.
        self.labels.clear();
        for window in windows {
            let key = WindowKey(window.key);
            let views = window
                .layout
                .iter()
                .flat_map(ChartLayout::charts)
                .map(|(id, chart)| (id, view(key, id, chart)))
                .collect();
            let mut restored =
                ChartWindow::new(window.layout.clone(), views, window.panels.clone());
            restored.frame = window.frame;
            // `follow_graph` reads its theme layers.
            self.open.insert(key, restored);
            // Below 2^53, so adding one can't overflow.
            self.next_key = self.next_key.max(window.key.saturating_add(1));
        }
        self.follow_graph(host);
        Ok(())
    }

    /// Lays the windows out again after an [undo](Host::undo) or a [redo](Host::redo) that
    /// walked `app_edits`, the edits its [`Walked`](achart_core::Walked) gave, and returns those
    /// that aren't the windows', for the app to apply. An app passes the app edits of every undo
    /// and redo through here before it applies its own, so its windows match the graph's.
    ///
    /// Each of the windows' app edits gives the windows it names their layouts. A chart that
    /// stays keeps its view and its range, and `view` gives what a chart that comes back
    /// plots, from its window's key, its id and its state; it comes back on the
    /// [starting range](Self::set_starting_range) (ADR 0066).
    ///
    /// Then a window whose graph window is gone closes, one left with neither a chart nor a panel
    /// closes, and a window of panels alone opens for each graph window that owns a node and has
    /// no window. An edit of the windows from a later version of this crate, which it can't read,
    /// is skipped.
    pub fn walked(
        &mut self,
        host: &Host,
        app_edits: &[Vec<u8>],
        mut view: impl FnMut(WindowKey, ChartId, &Chart) -> ChartView,
    ) -> Vec<Vec<u8>> {
        let mut others = Vec::new();
        for bytes in app_edits {
            if !edit::is_windows(bytes) {
                others.push(bytes.clone());
            } else if let Some(layouts) = edit::decode(bytes) {
                self.lay_out(layouts, &mut view);
            }
        }
        self.follow_graph(host);
        others
    }

    /// Gives each window of `layouts` its layout, opening it if it isn't open, as
    /// [`walked`](Self::walked) does.
    fn lay_out(
        &mut self,
        layouts: Vec<(WindowKey, Option<ChartLayout>)>,
        view: &mut impl FnMut(WindowKey, ChartId, &Chart) -> ChartView,
    ) {
        let starting = self.starting_range;
        let mut views = BTreeMap::new();
        let mut ranges = BTreeMap::new();
        let mut gone = BTreeSet::new();
        for (key, _) in &layouts {
            let Some(window) = self.open.get_mut(key) else {
                continue;
            };
            let charts = window.layout.iter().flat_map(ChartLayout::charts);
            for (id, chart) in charts {
                ranges.insert(id, chart.range);
                gone.extend(chart.panes.panes().iter().map(|pane| (id, pane.id)));
            }
            views.append(&mut window.views);
        }
        for (id, chart) in layouts
            .iter()
            .filter_map(|(_, layout)| layout.as_ref())
            .flat_map(ChartLayout::charts)
        {
            for pane in chart.panes.panes() {
                gone.remove(&(id, pane.id));
            }
        }
        self.gone_panes.append(&mut gone);
        for (key, mut layout) in layouts {
            let window = self
                .open
                .entry(key)
                .or_insert_with(|| ChartWindow::new(None, BTreeMap::new(), Vec::new()));
            let ids: Vec<ChartId> = layout
                .iter()
                .flat_map(ChartLayout::charts)
                .map(|(id, _)| id)
                .collect();
            for id in ids {
                let Some(chart) = layout.as_mut().and_then(|layout| layout.chart_mut(id)) else {
                    continue;
                };
                chart.range = ranges.remove(&id).unwrap_or(starting);
                let mut shown = views.remove(&id).unwrap_or_else(|| view(key, id, chart));
                shown.forget_pointer();
                window.views.insert(id, shown);
            }
            window.layout = layout;
            window.divider_drag = None;
            window.settle();
        }
    }

    /// Brings the windows in line with `host`'s graph: takes each chart the graph no longer has in
    /// its window out of the layout, with its view, so the layouts and the graph can't drift
    /// apart even when an app edit is missing, closes each window whose graph window is gone or
    /// that holds neither a chart nor a panel, opens a window of panels alone for each graph
    /// window that owns a node and has none, and gives each window its panels and the theme
    /// layers the graph holds for it and its charts.
    ///
    /// What the user holds down in a panel that left its window ends here, since no window sends
    /// the panel the release.
    fn follow_graph(&mut self, host: &Host) {
        let graph = host.graph();
        for (key, window) in &self.open {
            let here = Some(Owner::Window(WindowId(key.0)));
            let gone = window
                .panels
                .iter()
                .filter(|&&node| graph.owner(node) != here);
            gone.for_each(|&node| host.end_panel_presses(node));
        }
        for key in self.keys() {
            let id = WindowId(key.0);
            let panels = graph.owned_by(Owner::Window(id));
            let Some(window) = self.open.get_mut(&key) else {
                continue;
            };
            let gone: Vec<ChartId> = window
                .views
                .keys()
                .copied()
                .filter(|&chart| graph.chart(chart).is_none_or(|state| state.window != id))
                .collect();
            for chart in gone {
                // The chart is in the layout, since `views` holds a view for each of its charts.
                let _taken = window.take(chart);
            }
            if !graph.has_window(id) || (window.layout.is_none() && panels.is_empty()) {
                self.close_view(key);
                continue;
            }
            window.panel_state.keep(&panels);
            window.panels = panels;
            window.read_themes(key, graph, self.stack.as_ref());
        }
        for id in graph.windows() {
            let panels = graph.owned_by(Owner::Window(id));
            let key = WindowKey(id.0);
            if panels.is_empty() || self.open.contains_key(&key) {
                continue;
            }
            let mut opened = ChartWindow::new(None, BTreeMap::new(), panels);
            opened.read_themes(key, graph, self.stack.as_ref());
            self.open.insert(key, opened);
            self.next_key = self.next_key.max(id.0.saturating_add(1));
        }
    }

    /// Closes the window `key`, with its charts, and says whether it was open. The graph removes
    /// the window, its charts and the nodes and series they own, in one undo group with an app edit
    /// that takes its layout, so an undo opens it again (ADR 0062). A node that a chart in another
    /// window still draws passes to that chart with the settings it has ([`Graph::remove_window`]).
    /// If the pointer was on a linked chart, the charts linked to it in other windows stop
    /// following it.
    pub fn close(&mut self, host: &mut Host, key: WindowKey) -> bool {
        let Some(window) = self.open.get(&key) else {
            return false;
        };
        let id = WindowId(key.0);
        if host.graph().has_window(id) {
            host.graph_mut().begin_group();
            host.edit_keeping_settings(|graph| graph.remove_window(id));
            let graph = host.graph_mut();
            record(graph, &[Relaid::new(key, window.layout.clone(), None)]);
            graph.end_group();
        }
        self.close_view(key)
    }

    /// Closes the window `key` without an edit of the graph, as when the graph's window went, and
    /// says whether it was open.
    fn close_view(&mut self, key: WindowKey) -> bool {
        let Some(mut window) = self.remove(key) else {
            return false;
        };
        let left = window.hovered.and_then(|chart| window.let_go(chart));
        publish_crosshair(&self.bus, key, left, None);
        true
    }

    fn remove(&mut self, key: WindowKey) -> Option<ChartWindow> {
        if self.focused == Some(key) {
            self.focused = None;
        }
        self.open.remove(&key)
    }

    /// The open windows, by key.
    #[must_use]
    pub fn keys(&self) -> Vec<WindowKey> {
        self.open.keys().copied().collect()
    }

    /// The open window `key`.
    #[must_use]
    pub fn window(&self, key: WindowKey) -> Option<&ChartWindow> {
        self.open.get(&key)
    }

    /// The view of `chart` in the window `key`, for changing what it shows, such as its grid
    /// lines. `None` if the window isn't open or doesn't hold the chart.
    ///
    /// The app draws the window again after a change. No workspace keeps the settings of a view:
    /// the app gives them again to each view it makes for [`restore`](Self::restore) and
    /// [`walked`](Self::walked). Each draw sets the view's zone and legend origin. Input goes
    /// through [`input`](Self::input), which also tells the linked charts.
    pub fn view_mut(&mut self, key: WindowKey, chart: ChartId) -> Option<&mut ChartView> {
        self.open.get_mut(&key)?.views.get_mut(&chart)
    }

    /// The window with the keyboard, or `None` while another app has it.
    #[must_use]
    pub fn focused(&self) -> Option<WindowKey> {
        self.focused
    }

    /// Keeps `frame` as where the window `key` is and how large, for [`saved`](Self::saved) to
    /// give. An app passes on what
    /// [`MultiWindowApp::frame_changed`](crate::MultiWindowApp::frame_changed) gets. Does
    /// nothing if `key` isn't open.
    pub fn set_frame(&mut self, key: WindowKey, frame: WindowFrame) {
        if let Some(window) = self.open.get_mut(&key) {
            window.frame = frame;
        }
    }

    /// Where the window `key` is on screen and how large, as the event loop last reported it
    /// through [`set_frame`](Self::set_frame), or as the workspace saved it. An app answers
    /// [`MultiWindowApp::frame`](crate::MultiWindowApp::frame) with it. [`WindowFrame::NONE`]
    /// if the window isn't open or neither said anything yet.
    #[must_use]
    pub fn frame(&self, key: WindowKey) -> WindowFrame {
        self.open
            .get(&key)
            .map_or(WindowFrame::NONE, ChartWindow::window_frame)
    }

    /// Moves the chart `chart` from the window it is in to the window `to`, beside a chart there,
    /// with its view, link group and theme layer, which the graph keeps by the chart's id, and
    /// returns the key of the window it left if that closed. In a window with no chart, it
    /// becomes the only chart, wherever `beside` puts it.
    ///
    /// The host moves the graph's chart ([`Host::move_chart`]), which settles the settings of
    /// what the chart owns, in one undo group with the two windows' new layouts. The chart keeps
    /// its id. If it was the only chart of its window, and the window holds no panel, node or
    /// series, the window closes in the same group (ADR 0062).
    ///
    /// # Errors
    ///
    /// [`WindowError::Layout`] if no window has the chart or the target's layout refuses it, as
    /// when it would be too deep, [`WindowError::NoSuchWindow`] if `to` isn't open,
    /// [`WindowError::SameWindow`] if the chart is in it already, and [`WindowError::Edit`] if
    /// the host refuses the move. Nothing changes then.
    pub fn move_chart(
        &mut self,
        host: &mut Host,
        chart: ChartId,
        to: WindowKey,
        beside: Beside,
    ) -> Result<Option<WindowKey>, WindowError> {
        let from = self
            .open
            .iter()
            .find(|(_, window)| window.views.contains_key(&chart))
            .map(|(&key, _)| key)
            .ok_or(ChartLayoutError::NoSuchChart(chart))?;
        if from == to {
            return Err(WindowError::SameWindow(from));
        }
        let mut target = self
            .open
            .get(&to)
            .cloned()
            .ok_or(WindowError::NoSuchWindow(to))?;
        let mut source = self
            .open
            .get(&from)
            .cloned()
            .ok_or(WindowError::NoSuchWindow(from))?;
        let before = [source.layout.clone(), target.layout.clone()];
        // The pointer stays over `from`, so the crosshair it drew on the chart goes.
        let left = source.let_go(chart);
        let (state, mut view) = source.take(chart)?;
        view.forget_pointer();
        target.put(chart, state, view, beside)?;
        // Both layouts changed on copies, so a refusal leaves the windows as they were.
        host.graph_mut().begin_group();
        if let Err(error) = host.move_chart(chart, WindowId(to.0)) {
            return Err(abandon(host, error.into()));
        }
        let [source_before, target_before] = before;
        let graph = host.graph_mut();
        record(
            graph,
            &[
                Relaid::new(from, source_before, source.layout.as_ref()),
                Relaid::new(to, target_before, target.layout.as_ref()),
            ],
        );
        graph.end_group();
        source.read_themes(from, graph, self.stack.as_ref());
        target.read_themes(to, graph, self.stack.as_ref());
        self.open.insert(to, target);
        let closed = if graph.has_window(WindowId(from.0)) {
            self.open.insert(from, source);
            None
        } else {
            self.remove(from);
            Some(from)
        };
        publish_crosshair(&self.bus, from, left, None);
        Ok(closed)
    }

    /// Moves the panel `node` from the open window that owns it to the open window `to`
    /// (ADR 0062, #326), settling its settings for `to`'s layers in one undo group, and returns
    /// the key of the window it left if that closed because it held nothing else.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if `to` isn't open, [`WindowError::NoSuchPanel`] if no open
    /// window holds `node`, [`WindowError::SameWindow`] if `node` is in `to` already, and
    /// [`WindowError::Edit`] if the host refuses the owner change. Nothing changes then.
    pub fn move_panel(
        &mut self,
        host: &mut Host,
        node: NodeId,
        to: WindowKey,
    ) -> Result<Option<WindowKey>, WindowError> {
        if !self.open.contains_key(&to) {
            return Err(WindowError::NoSuchWindow(to));
        }
        let from = self
            .panel_window(node)
            .ok_or(WindowError::NoSuchPanel(node))?;
        if from == to {
            return Err(WindowError::SameWindow(from));
        }
        let had_focus = self
            .open
            .get(&from)
            .is_some_and(|window| window.panel_state.focus == Some(node));
        host.graph_mut().begin_group();
        if let Err(error) = host.set_owner(Subject::Node(node), Some(Owner::Window(WindowId(to.0))))
        {
            return Err(abandon(host, error.into()));
        }
        let from_id = WindowId(from.0);
        let closed = if holds_nothing(host.graph(), from_id) {
            host.graph_mut().remove_window(from_id);
            true
        } else {
            false
        };
        host.graph_mut().end_group();
        if had_focus {
            let _handled = host.panel_input(node, Event::Text(TextEvent::FocusLost));
        }
        self.follow_graph(host);
        Ok(closed.then_some(from))
    }

    /// Makes the chart `chart` of the window `key` show `range`, and returns whether that changed
    /// it, so the window should draw again. A chart's range is view state, so this is no undo
    /// step (ADR 0066). To show a new symbol or timeframe on a range, set the range last.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, and [`WindowError::Layout`] if it
    /// has no such chart.
    pub fn set_range(
        &mut self,
        key: WindowKey,
        chart: ChartId,
        range: ChartRange,
    ) -> Result<bool, WindowError> {
        let window = self
            .open
            .get_mut(&key)
            .ok_or(WindowError::NoSuchWindow(key))?;
        let state = window
            .layout
            .as_mut()
            .and_then(|layout| layout.chart_mut(chart))
            .ok_or(ChartLayoutError::NoSuchChart(chart))?;
        let changed = state.range != range;
        state.range = range;
        // The range was picked for what the chart shows now.
        self.labels.remove(&chart);
        Ok(changed)
    }

    /// Sets the range that charts start on: those the shell opens or splits off, and those an undo
    /// or a redo brings back. It is [`ChartRange::All`] until the app sets it. Setting it doesn't
    /// move the charts already open.
    ///
    /// An open chart goes to this range when its symbol or timeframe changes while it is on a
    /// fixed range of times, whoever changed it: a call here, [`Host::open_entry`] or an undo. A
    /// chart that follows its newest rows keeps its bar width, except when its timeframe changes
    /// while its bars are less than a pixel apart, too close to tell one from the next. The
    /// windows look for such a change, in all of them, when one draws or takes input and when
    /// they [ask for older rows](Self::load_older_rows). So an edit that is taken back before then
    /// moves nothing, and until then [`saved`](Self::saved) and [`window`](Self::window) give the
    /// range as it was.
    pub fn set_starting_range(&mut self, range: ChartRange) {
        self.starting_range = range;
    }

    /// Loads the source of the chart `chart` in the window `key` in `timeframe` and names the
    /// chart by it, in one undo group (ADR 0064). The step's label is "Timeframe changed", or that
    /// of the group the app has open. The source is the one the View names: that of the series the
    /// first pane's readout reads. Other sources on the chart stay as they are. If another chart
    /// draws or owns the source, this one gets a copy of it, which it owns. A source that nothing
    /// owns stays so. The next draw or input may move the chart to the
    /// [starting range](Self::set_starting_range).
    ///
    /// The source marks the setting that picks its timeframe
    /// ([`SettingsSchema::timeframe_field`](achart_abi::settings_schema::SettingsSchema::timeframe_field)).
    /// Returns [`TimeframeOutcome::NotOffered`] if the source lacks the timeframe, and
    /// [`TimeframeOutcome::LeftToApp`] if it marks no such setting and the chart has another name.
    /// Neither changes anything.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, [`WindowError::Layout`] if it has
    /// no such chart, and [`WindowError::Source`] if the source can't load the timeframe, as when
    /// a value for the chart's symbol overrides it.
    pub fn set_timeframe(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        chart: ChartId,
        timeframe: &str,
    ) -> Result<TimeframeOutcome, WindowError> {
        let window = self.open.get(&key).ok_or(WindowError::NoSuchWindow(key))?;
        let shown = window
            .chart(chart)
            .ok_or(ChartLayoutError::NoSuchChart(chart))?;
        let pane = shown.panes.panes().first();
        let source = pane.and_then(|pane| host.source_node(chart, pane.id));
        host.load_timeframe(chart, source, timeframe)
            .map_err(|error| WindowError::Source(Box::new(error)))
    }

    /// Puts the chart `chart` of the window `key` in `group`, or removes it from its link group
    /// with `None`, recording a layout app edit in the graph's undo history, and returns whether
    /// its group changed (ADR 0064).
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, and [`WindowError::Layout`] if it
    /// has no such chart.
    pub fn set_link_group(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        chart: ChartId,
        group: Option<LinkGroup>,
    ) -> Result<bool, WindowError> {
        let window = self
            .open
            .get_mut(&key)
            .ok_or(WindowError::NoSuchWindow(key))?;
        let old = window
            .chart(chart)
            .ok_or(ChartLayoutError::NoSuchChart(chart))?
            .link;
        if old == group {
            return Ok(false);
        }
        let before = window.layout.clone();
        if window.hovered == Some(chart) {
            follow_in_window(window, chart, None);
            publish_crosshair(&self.bus, key, old, None);
        }
        if let Some(state) = window
            .layout
            .as_mut()
            .and_then(|layout| layout.chart_mut(chart))
        {
            state.link = group;
        }
        window.divider_drag = None;
        record(
            host.graph_mut(),
            &[Relaid::new(key, before, window.layout.as_ref())],
        );
        Ok(true)
    }

    /// Replaces the panes of the chart `chart` in the window `key`, and returns whether they
    /// changed.
    ///
    /// The change is one step of the graph's undo history. If the app has a group open, the change
    /// joins it, so adding a pane and the series in it can be undone together.
    ///
    /// If `panes` leaves out a pane the chart had, a drawing in progress on that pane is dropped,
    /// and the graph removes the pane's drawings and takes it out of every series' placements
    /// ([`Graph::remove_pane`]). An undo restores the drawings and the placements.
    ///
    /// A drag of a divider between the window's charts ends where it is. It keeps an undo step of its
    /// own, unless the app has a group open, which it then joins.
    ///
    /// A series placed on an axis the chart doesn't have isn't drawn. Before removing an axis from
    /// a pane that stays, move its series to another axis.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, and [`WindowError::Layout`] if the
    /// window or the graph has no such chart. Nothing changes then.
    pub fn set_panes(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        chart: ChartId,
        panes: PaneLayout,
    ) -> Result<bool, WindowError> {
        let window = self
            .open
            .get_mut(&key)
            .ok_or(WindowError::NoSuchWindow(key))?;
        let old = window
            .chart(chart)
            .filter(|_| host.graph().chart(chart).is_some())
            .ok_or(ChartLayoutError::NoSuchChart(chart))?;
        // The layouts themselves also differ in the ids they give out next.
        if old.panes.panes() == panes.panes() {
            return Ok(false);
        }
        let gone: Vec<PaneId> = old
            .panes
            .panes()
            .iter()
            .map(|pane| pane.id)
            .filter(|&id| panes.pane(id).is_none())
            .collect();
        let _ended = end_divider_drag(window, key, host.graph_mut());
        for &pane in &gone {
            host.forget_drawing_pane(chart, pane);
        }
        let before = window.layout.clone();
        if let Some(state) = window
            .layout
            .as_mut()
            .and_then(|layout| layout.chart_mut(chart))
        {
            state.panes = panes;
        }
        let relaid = [Relaid::new(key, before, window.layout.as_ref())];
        let graph = host.graph_mut();
        graph.begin_group();
        // `remove_pane` records the layout edit itself, so only a change that removes no pane records
        // it here. Several removals record the same edit, which is safe to apply more than once.
        if gone.is_empty() {
            record(graph, &relaid);
        }
        for &pane in &gone {
            // This can't fail: the graph has the chart.
            let _removed = graph.remove_pane(chart, pane, layout_edit(&relaid));
        }
        graph.end_group();
        Ok(true)
    }

    /// Sets the panes that charts made by the shell start with, whether in a split or a new window.
    ///
    /// Until the app calls this, they start with the default single pane. Existing charts keep
    /// theirs.
    pub fn set_new_chart_panes(&mut self, panes: PaneLayout) {
        self.new_chart_panes = panes;
    }

    /// Acts on `input` in the window `key`, of `size`, and says whether the windows should draw
    /// again and whether a chart or a panel used it. Other windows may have changed too, once
    /// the bus delivers the crosshair this publishes and [`receive`](Self::receive) applies it.
    ///
    /// Host-reserved chords ([`set_reserved_chords`](Self::set_reserved_chords)), the plain
    /// window's host bar / open dropdown, the title-bar `Shells` entry, and hidden privileged
    /// panel marks are intercepted first, before any shell, panel or chart sees the event
    /// (ADR 0064). Panels and any running shell get remaining input next (ADR 0063): a pointer
    /// event goes to what captured the pointer with a press, else to the focused panel's popover
    /// if it holds the point, else to the topmost item under it, and what it left gets
    /// [`PointerAction::Left`]. A press moves the window's keyboard to the panel or the chart it
    /// lands on, which closes a popover elsewhere. A press on a failed panel's notice restarts
    /// or closes the panel. With the keyboard on that notice, Tab and Shift+Tab move between
    /// Restart and Close, and Enter or Space presses the focused button.
    /// F6 visits shown panels in placement order, then returns to the focused chart.
    /// Shift+F6 reverses the order. The app can remap both with [`ReservedChords`].
    /// A key goes to the shell or panel with the keyboard, if one has it,
    /// and to the focused chart otherwise; the app runs the [`Keymap`](crate::Keymap) for a key
    /// nothing used, so a text field gets the letters a command is bound to.
    ///
    /// A panel's answer may wake its node, which runs at the next step.
    ///
    /// When something above the window takes the pointer, call
    /// [`leave_pointer`](Self::leave_pointer).
    ///
    /// # Errors
    ///
    /// As [`ChartView::input`].
    pub fn input(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        input: &Input,
        size: LogicalSize<u32>,
    ) -> Result<Routed, DesktopError> {
        let was_dragging = self.is_dragging(host, key);
        let routed = self.route_input(host, key, input, size);
        let left = self.end_unheard_press(host, key, input);
        let mut routed = routed?;
        routed.redraw |= left;
        if let Input::Pointer(event) = input {
            routed.redraw |= self.follow_hovered(host, (key, size), event, was_dragging);
        }
        Ok(routed)
    }

    /// Does what [`input`](Self::input) says, except for telling a panel of a release that
    /// something else took.
    fn route_input(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        input: &Input,
        size: LogicalSize<u32>,
    ) -> Result<Routed, DesktopError> {
        self.forget_gone_panes(host);
        self.sync_shell_state(host, None);
        self.reset_stale_ranges(host.graph());
        if let Some(routed) = self.intercept_reserved_chord(host, key, input) {
            return Ok(routed);
        }
        if self.captured_drawing_input(host, key, input) {
            return Ok(Routed {
                used: true,
                redraw: true,
            });
        }
        let bar_left_redraw = match self.intercept_plain_input(host, (key, size), input) {
            PlainInputOutcome::Handled(routed) => return Ok(routed),
            PlainInputOutcome::PassThrough { redraw } => redraw,
        };
        if let Some(mut routed) = self.intercept_hidden_marks(key, input) {
            routed.redraw |= bar_left_redraw;
            return Ok(routed);
        }
        if let Input::Pointer(event) = input
            && let Some(mut routed) = self.active_divider_input(host, (key, size), event)
        {
            routed.redraw |= bar_left_redraw;
            return Ok(routed);
        }
        let was_captured = self
            .open
            .get(&key)
            .is_some_and(|window| window.panel_state.captured.is_some());
        let mut routed = Routed {
            redraw: bar_left_redraw,
            ..Routed::default()
        };
        let (to_charts, taken) = match self.route_to_panel(host, (key, size), input, &mut routed) {
            ForCharts::Nothing => return Ok(routed),
            ForCharts::Leave(event) => (Input::Pointer(event), true),
            ForCharts::All => (input.clone(), false),
        };
        if !taken
            && !was_captured
            && let Input::Pointer(event) = &to_charts
            && self.divider_input(host, (key, size), event, &mut routed)?
        {
            return Ok(routed);
        }
        if !taken
            && !was_captured
            && let Some(button) = self.empty_state_input(key, &to_charts)
        {
            routed.used = button.used;
            return Ok(routed);
        }
        self.charts_input(host, (key, size), (&to_charts, taken), &mut routed)?;
        Ok(routed)
    }

    /// Drops the frames and the drawings in progress of the panes that went since the last input or
    /// draw. [`walked`](Self::walked) has no host to do it itself.
    fn forget_gone_panes(&mut self, host: &mut Host) {
        for (chart, pane) in std::mem::take(&mut self.gone_panes) {
            host.forget_drawing_pane(chart, pane);
        }
    }

    /// Keep a drag on the starting pane even over a panel or divider.
    fn captured_drawing_input(&self, host: &mut Host, key: WindowKey, input: &Input) -> bool {
        if matches!(input, Input::Pointer(_) | Input::Key(_))
            && let Some(window) = self.open.get(&key)
            && let Some(id) = window
                .views
                .keys()
                .copied()
                .find(|&id| host.drawing_captured(id))
        {
            return host.drawing_input(id, input);
        }
        false
    }

    /// Intercepts reserved chords before the shell, panels and charts (ADR 0064).
    fn intercept_reserved_chord(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        input: &Input,
    ) -> Option<Routed> {
        let Input::Key(event) = input else {
            return None;
        };
        let action = self.reserved_chords.matches(event, self.primary)?;
        match action {
            ReservedAction::FocusNext | ReservedAction::FocusPrevious => {
                let redraw =
                    event.state == KeyState::Pressed && self.cycle_focus(host, key, action);
                Some(Routed { redraw, used: true })
            }
            ReservedAction::Shells => {
                if !host.uses_shells() {
                    return None;
                }
                let redraw = event.state == KeyState::Pressed && self.open_shells_menu(host, key);
                Some(Routed { redraw, used: true })
            }
            ReservedAction::Save
            | ReservedAction::Settings
            | ReservedAction::Panic
            | ReservedAction::Inspect => {
                if event.state == KeyState::Pressed {
                    self.effects.push(ShellEffect::Reserved {
                        window: key,
                        action,
                    });
                }
                Some(Routed {
                    redraw: false,
                    used: true,
                })
            }
        }
    }

    fn cycle_focus(&mut self, host: &mut Host, key: WindowKey, action: ReservedAction) -> bool {
        let Some(window) = self.open.get_mut(&key) else {
            return false;
        };
        let mut shown = window.shown_panels();
        // Keep the first placement even when walking backward.
        let mut seen = BTreeSet::new();
        shown.retain(|panel| seen.insert(panel.node));
        if action == ReservedAction::FocusPrevious {
            shown.reverse();
        }
        let next = shown
            .iter()
            .position(|panel| Some(panel.node) == window.panel_state.focus)
            .map_or(0, |index| index + 1);
        let target = if let Some(panel) = shown.get(next) {
            Some(panel.node)
        } else if window.focus().is_some() {
            None
        } else if let Some(first) = shown.first() {
            Some(first.node)
        } else {
            return false;
        };
        let state = &mut window.panel_state;
        let dismiss = state.plain.blocks_panel_text();
        if dismiss {
            state.plain.close_dropdown();
        }
        let moved = panels::move_focus(host, WindowId(key.0), state, target);
        self.sync_shell_state(host, None);
        moved || dismiss
    }

    /// Continues or finishes an active divider drag before panel/shell routing so moving over or
    /// releasing another button over a panel or shell cannot orphan the drag.
    fn active_divider_input(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        event: &PointerEvent,
    ) -> Option<Routed> {
        let window = self.open.get_mut(&key)?;
        window.divider_drag.as_ref()?;
        let (changed, commit) = drag_divider(window, key, event, size);
        if let Some(relaid) = commit {
            record(host.graph_mut(), &[relaid]);
        }
        Some(Routed {
            redraw: changed,
            used: true,
        })
    }

    fn intercept_hidden_marks(&mut self, key: WindowKey, input: &Input) -> Option<Routed> {
        let window = self.open.get_mut(&key)?;
        if window.panel_state.captured.is_some() || window.divider_drag.is_some() {
            return None;
        }
        hidden_marks_input(
            &mut window.panel_state.hidden_marks,
            &mut window.panel_state.cursor,
            input,
        )
    }

    fn charts_input(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        (to_charts, taken): (&Input, bool),
        routed: &mut Routed,
    ) -> Result<(), DesktopError> {
        let Some(window) = self.open.get_mut(&key) else {
            return Ok(());
        };
        if !taken && drawing_input(window, host, to_charts, size) {
            routed.redraw = true;
            routed.used = true;
            return Ok(());
        }
        let graph = host.graph();
        let focused = window.focus();
        let moves = match to_charts {
            Input::Pointer(event) => pointer_input(window, graph, event, size)?,
            Input::Wheel(event) => {
                let Some((id, _)) = window.chart_at(event.point, size) else {
                    return Ok(());
                };
                view_moved(window, graph, id, to_charts, size)?
            }
            Input::Touch(event) => {
                let Some(id) = touched_chart(window, event, size) else {
                    return Ok(());
                };
                view_moved(window, graph, id, to_charts, size)?
            }
            Input::Key(_) => {
                let Some(focus) = window.focus() else {
                    return Ok(());
                };
                view_moved(window, graph, focus, to_charts, size)?
            }
        };
        // The shell marks the active chart, which a press or a tap changes.
        routed.redraw |= moves.changed || window.focus() != focused;
        for (chart, time) in moves.moved {
            self.share_crosshair(key, chart, time);
        }
        if !taken {
            routed.used = moves.changed;
        }
        Ok(())
    }

    /// Handles hovering and grabbing a chart layout divider in window `key`: shows a resize
    /// cursor while over one and starts a drag on a primary press (ADR 0064). Active drags are
    /// handled before panel routing by [`active_divider_input`](Self::active_divider_input).
    fn divider_input(
        &mut self,
        host: &mut Host,
        (key, size): (WindowKey, LogicalSize<u32>),
        event: &PointerEvent,
        routed: &mut Routed,
    ) -> Result<bool, DesktopError> {
        let Some(window) = self.open.get_mut(&key) else {
            return Ok(false);
        };
        let Some((divider, direction)) = hit_divider(window, event, size) else {
            return Ok(false);
        };
        window.panel_state.cursor = divider_cursor(direction);
        let left_chart = clear_hovered_chart(window, host.graph(), event, size)?;
        if event.action == PointerAction::Pressed(Button::Primary) {
            if let Some(before) = window.layout.clone() {
                window.divider_drag = Some(DividerDrag {
                    divider,
                    direction,
                    start: event.point,
                    before,
                });
                // The divider now owns the grab rather than the charts.
                window.panel_state.captured = None;
            }
            routed.used = true;
        }
        if let Some((left, changed)) = left_chart {
            routed.redraw |= changed;
            self.share_crosshair(key, left, None);
        }
        Ok(true)
    }

    /// Shows `symbol` on the chart `chart` of the window `key` and on every chart linked to it
    /// in any window, and returns those whose symbol changed, in the order of the windows' keys
    /// and of each layout's charts. The host sets each chart's symbol
    /// ([`Host::set_chart_symbol`]), in one undo group, and the change goes out on `symbol.1`
    /// for plugins. The step's label is "Symbol changed", or that of the group the app has open.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, [`WindowError::Layout`] if it
    /// has no such chart, and [`WindowError::Edit`] if the host refuses a chart's symbol. Nothing
    /// changes then.
    pub fn set_symbol(
        &mut self,
        host: &mut Host,
        key: WindowKey,
        chart: ChartId,
        symbol: &str,
    ) -> Result<Vec<SymbolChanged>, WindowError> {
        let window = self.open.get(&key).ok_or(WindowError::NoSuchWindow(key))?;
        let link = window
            .chart(chart)
            .ok_or(ChartLayoutError::NoSuchChart(chart))?
            .link;
        let charts = match link {
            Some(group) => self.charts_in(group),
            None => vec![(key, chart)],
        };
        let changed = set_symbols(host, &charts, symbol)?;
        if let Some(LinkGroup(group)) = link {
            let message = SymbolChange {
                source: publisher(key),
                group: Some(group),
                symbol: symbol.into(),
            };
            publish(&self.bus, &message);
        }
        Ok(changed)
    }

    /// Applies the crosshairs the bus delivered since the last call to the charts of their link
    /// group, in every window but the one that published them, and the symbols plugins published
    /// to the charts of their group in every window, each symbol in one undo group. Returns
    /// whether a window should draw again, and each chart whose symbol changed. It also asks for
    /// the older rows the charts want ([`load_older_rows`](Self::load_older_rows)).
    ///
    /// A message that doesn't decode is skipped: a plugin with the `bus` permission can publish
    /// anything on the topics. So is a symbol the host refuses to set. A window's own symbol
    /// changes were set in every window when it published them.
    ///
    /// `before_edit` runs once, just before the first symbol that would change a chart. It doesn't
    /// run when no symbol does, or for crosshairs, which aren't edits.
    ///
    /// A symbol is an edit that doesn't come from the palette. An app with a
    /// [`PaletteLayer`](crate::PaletteLayer) calls
    /// [`before_outside_edit`](crate::PaletteLayer::before_outside_edit) in the hook, so an open
    /// preview is taken back before the symbol joins its undo group (ADR 0075).
    ///
    /// The returned `bool` leaves out what the hook changed, which the app knows from the hook.
    pub fn receive(
        &mut self,
        host: &mut Host,
        before_edit: &mut dyn FnMut(&mut Self, &mut Host),
    ) -> (bool, Vec<SymbolChanged>) {
        let mut hook = Some(before_edit);
        let changed = self.receive_crosshairs();
        let mut symbols = Vec::new();
        for (group, symbol) in self.plugin_symbols() {
            let mut charts = self.charts_in(group);
            if !any_shows_another(host, &charts, &symbol) {
                continue;
            }
            if let Some(hook) = hook.take() {
                hook(self, host);
                // The hook may have changed the layouts.
                charts = self.charts_in(group);
            }
            if let Ok(set) = set_symbols(host, &charts, &symbol) {
                symbols.extend(set);
            }
        }
        self.load_older_rows(host);
        (changed || !symbols.is_empty(), symbols)
    }

    /// Applies crosshairs as [`receive`](Self::receive) does and leaves plugin symbols for the app.
    ///
    /// Call this instead of `receive` on each delivery, including while lookups run, and
    /// [`load_older_rows`](Self::load_older_rows) with it. The flag
    /// reports a crosshair redraw. Each nonempty group gets requests in bus order, even
    /// for the symbol already shown: it can supersede a pending change.
    ///
    /// Keep only the newest request per group, including across deliveries. Drop older
    /// responses and discard pending requests when the user chooses another symbol or
    /// replaces the workspace. Before accepting, recheck that the source mapping still fits.
    #[must_use]
    pub fn receive_deferred(&mut self) -> (bool, Vec<SymbolRequest>) {
        let changed = self.receive_crosshairs();
        let requests = self
            .plugin_symbols()
            .filter_map(|(group, symbol)| {
                let charts = self.charts_in(group);
                (!charts.is_empty()).then_some(SymbolRequest {
                    group,
                    symbol,
                    charts,
                })
            })
            .collect();
        (changed, requests)
    }

    /// Applies a deferred plugin symbol without publishing it again.
    ///
    /// Finish all lookups first. If membership changed or the charts already show the
    /// symbol, returns `Ok(None)` without calling `before_edit`. Otherwise the hook runs once.
    /// `Ok(Some(changes))` lists the labels changed. The list is empty if the hook changed
    /// membership or left all charts showing the symbol.
    ///
    /// In the hook, call [`PaletteLayer::before_outside_edit`](crate::PaletteLayer::before_outside_edit)
    /// to cancel any preview, then [`Graph::begin_group`] to group labels with source edits.
    /// For `Some`, make the source edits for the returned changes and call [`Graph::end_group`]
    /// even for an empty list. On a source failure or `Err`, call [`Graph::abandon_group`].
    /// For `None`, there is no group to close.
    ///
    /// # Errors
    ///
    /// [`WindowError::Edit`] if the host refuses a label after the hook ran.
    pub fn accept_symbol(
        &mut self,
        host: &mut Host,
        request: SymbolRequest,
        before_edit: impl FnOnce(&mut Self, &mut Host),
    ) -> Result<Option<Vec<SymbolChanged>>, WindowError> {
        let SymbolRequest {
            group,
            symbol,
            charts,
        } = request;
        if self.charts_in(group) != charts || !any_shows_another(host, &charts, &symbol) {
            return Ok(None);
        }
        before_edit(self, host);
        if self.charts_in(group) != charts {
            return Ok(Some(Vec::new()));
        }
        set_symbols(host, &charts, &symbol).map(Some)
    }

    /// Moves each chart whose symbol or timeframe changed since the last call, and whose range
    /// doesn't suit the new rows, to the starting range. It covers every window, so one that isn't
    /// drawn doesn't save a stale range.
    fn reset_stale_ranges(&mut self, graph: &Graph) {
        let mut labels = BTreeMap::new();
        for window in self.open.values_mut() {
            let Some(layout) = &mut window.layout else {
                continue;
            };
            for &chart in window.views.keys() {
                let Some(state) = graph.chart(chart) else {
                    continue;
                };
                let label = Label {
                    symbol: state.symbol.clone(),
                    timeframe: state.timeframe.clone(),
                };
                if let Some(old) = self.labels.get(&chart)
                    && *old != label
                    && let Some(shown) = layout.chart_mut(chart)
                    && is_stale(shown.range, old, &label)
                {
                    shown.range = self.starting_range;
                }
                labels.insert(chart, label);
            }
        }
        self.labels = labels;
    }

    fn receive_crosshairs(&mut self) -> bool {
        let mut changed = false;
        for delivered in self.crosshairs.take() {
            if let Ok(crosshair) = Crosshair::decode(&delivered.message) {
                changed |= self.follow_crosshair(&crosshair);
            }
        }
        changed
    }

    fn plugin_symbols(&self) -> impl Iterator<Item = (LinkGroup, String)> + use<> {
        self.symbols.take().into_iter().filter_map(|delivered| {
            let change = SymbolChange::decode(&delivered.message).ok()?;
            if change.source.starts_with(PUBLISHER_PREFIX) {
                return None;
            }
            Some((LinkGroup(change.group?), change.symbol))
        })
    }

    /// Each chart of the link group `group`, with its window's key, in the order of the keys and
    /// of each layout's charts.
    fn charts_in(&self, group: LinkGroup) -> Vec<(WindowKey, ChartId)> {
        self.open
            .iter()
            .flat_map(|(&key, window)| {
                let charts = window
                    .layout
                    .iter()
                    .flat_map(|layout| layout.charts_in(group));
                charts.map(move |chart| (key, chart)).collect::<Vec<_>>()
            })
            .collect()
    }

    /// The graph's charts the window `key` shows, which the host gets ready before it draws
    /// with [`Host::before_frame`](crate::Host::before_frame). Empty if the window isn't open.
    #[must_use]
    pub fn shown_charts(&self, key: WindowKey) -> Vec<ChartId> {
        self.open
            .get(&key)
            .into_iter()
            .flat_map(|window| window.views.keys().copied())
            .collect()
    }

    /// The draw list for the window `key`, of `size`: each chart in its area, and a line on
    /// each divider between them. Empty if the window isn't open.
    ///
    /// `series` runs the graph's series, and the host gets those on the window's
    /// [charts](Self::shown_charts) ready first. A chart draws a series again only when its
    /// frame, rows or settings changed, and its last list otherwise (ADR 0065).
    ///
    /// A chart with a theme layer of its own draws with colours and lengths in place of tokens,
    /// from its theme ([`Theme::resolve_tokens`]), so the window's renderer draws it as its theme
    /// says, its background included, on the background's step of the ladder of surfaces. The
    /// rest keep their tokens for the window's [theme](Self::theme), and aren't resolved again.
    ///
    /// # Errors
    ///
    /// As [`ChartView::draw`].
    pub fn draw(
        &mut self,
        graph: &Graph,
        series: &mut SeriesInstances,
        key: WindowKey,
        size: LogicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError> {
        self.draw_charts((graph, series), (key, size), None, None)
    }

    /// As [`draw`](Self::draw), measuring axis and legend text through `measure` in each chart's
    /// effective theme (its own layer over the window's layer over `theme`) so y-axis gutters,
    /// label placement and per-value legend paints follow the renderer's fonts.
    ///
    /// # Errors
    ///
    /// As [`ChartView::draw_measured`].
    pub fn draw_measured(
        &mut self,
        (graph, series): (&Graph, &mut SeriesInstances),
        key: WindowKey,
        size: LogicalSize<u32>,
        (theme, measure): (&Theme, &dyn Measure),
    ) -> Result<Vec<Command>, DesktopError> {
        self.draw_charts((graph, series), (key, size), Some((theme, measure)), None)
    }

    /// Builds the draw list for the window `key`'s charts, optionally measuring labels with
    /// `measured`.
    fn draw_charts(
        &mut self,
        (graph, series): (&Graph, &mut SeriesInstances),
        (key, size): (WindowKey, LogicalSize<u32>),
        measured: Option<(&Theme, &dyn Measure)>,
        mut drawings: Option<&mut crate::host::tools::Drawings>,
    ) -> Result<Vec<Command>, DesktopError> {
        self.reset_stale_ranges(graph);
        let zone = &self.zone.offsets;
        let Some(window) = self.open.get_mut(&key) else {
            return Ok(Vec::new());
        };
        let (Some(layout), Some(_)) = (window.layout.as_ref(), window.charts_shown(size)) else {
            return Ok(Vec::new());
        };
        // Every view gets its origin, so a chart the items hide doesn't keep an old one.
        let places: Vec<_> = (window.views.keys())
            .map(|&id| window.legend_place(id))
            .collect();
        for (view, (origin, header_width)) in window.views.values_mut().zip(places) {
            view.set_legend_origin(origin);
            view.set_header_width(header_width);
            // It says whether the zone changed, and the chart draws below either way.
            let _changed = view.set_zone(zone.clone());
        }
        let mut commands = Vec::new();
        for (id, area) in window.chart_areas(size) {
            let (Some(view), Some(chart)) = (window.views.get_mut(&id), layout.chart(id)) else {
                continue;
            };
            let chart_theme = window.themed.charts.get(&id);
            let mut drawn = match measured {
                Some((app_theme, measure)) => {
                    let theme = chart_theme
                        .or(window.themed.window.as_ref())
                        .unwrap_or(app_theme);
                    if let Some(drawings) = drawings.as_deref_mut() {
                        view.draw_with_overlays(
                            (graph, series),
                            (id, chart, area),
                            (theme, measure),
                            &mut drawings.overlay(graph, id),
                        )?
                    } else {
                        view.draw_in_measured((graph, series), (id, chart), area, (theme, measure))?
                    }
                }
                None => view.draw_in(graph, series, (id, chart), area)?,
            };
            if let Some(theme) = chart_theme {
                theme.resolve_tokens(&mut drawn, Theme::BACKGROUND_STEP);
            }
            commands.extend(drawn);
        }
        commands.extend(window.dividers(size));
        Ok(commands)
    }

    /// Publishes the crosshair of the chart `chart` in the window `key`, if it's in a link
    /// group, after the window's own linked charts followed it.
    pub(super) fn share_crosshair(&self, key: WindowKey, chart: ChartId, time: Option<Timestamp>) {
        let link = self
            .open
            .get(&key)
            .and_then(|window| window.chart(chart))
            .and_then(|state| state.link);
        publish_crosshair(&self.bus, key, link, time);
    }

    fn follow_crosshair(&mut self, crosshair: &Crosshair) -> bool {
        let Some(group) = crosshair.group.map(LinkGroup) else {
            return false;
        };
        let time = crosshair.at.map(|at| at.time);
        let mut changed = false;
        for (&key, window) in &mut self.open {
            if publisher(key) == crosshair.source {
                continue;
            }
            let linked = window.layout.as_ref().map(|layout| layout.charts_in(group));
            for id in linked.into_iter().flatten() {
                if let Some(view) = window.views.get_mut(&id) {
                    changed |= view.follow(time);
                }
            }
        }
        changed
    }
}

/// The windows that `app_edit`, one side of an app edit [`Windows`] recorded, lays out, in the
/// order it names them, or `None` if the bytes aren't such an edit (#473, ADR 0066).
///
/// The two sides of an edit, its `apply` and its `take_back`, name the same windows, so either
/// gives them. An app that repairs a workspace at load passes each saved step's app edits
/// through here to find those that lay out a window the repair changed, and drops those steps
/// with [`Graph::end_repair_with`]. It reads every tag this crate ever wrote; an app's own
/// bytes, a later version's tag and bytes that break off give `None`.
#[must_use]
pub fn layout_edit_windows(app_edit: &[u8]) -> Option<Vec<WindowKey>> {
    let layouts = edit::decode(app_edit)?;
    Some(layouts.into_iter().map(|(key, _)| key).collect())
}

/// Whether any of `charts` shows a symbol other than `symbol`.
fn any_shows_another(host: &Host, charts: &[(WindowKey, ChartId)], symbol: &str) -> bool {
    charts.iter().any(|&(_, chart)| {
        host.graph()
            .chart(chart)
            .is_some_and(|state| state.symbol != symbol)
    })
}

/// Whether `range`, picked for a chart of `old`, doesn't suit it as `new`.
///
/// A fixed range of times doesn't: the new rows may not reach those times, or may fill them with
/// thousands of bars. Bars less than a pixel apart don't once the timeframe changes, since nobody
/// picked that width to read bars at.
fn is_stale(range: ChartRange, old: &Label, new: &Label) -> bool {
    match range {
        ChartRange::All => false,
        ChartRange::Fixed(_) => true,
        ChartRange::Latest(latest) => old.timeframe != new.timeframe && latest.bar_width() < 1.0,
    }
}

/// Shows `symbol` on each of `charts` whose symbol differs, through the host, in one undo group,
/// and returns them with the symbols they had. On a refusal the group is abandoned.
fn set_symbols(
    host: &mut Host,
    charts: &[(WindowKey, ChartId)],
    symbol: &str,
) -> Result<Vec<SymbolChanged>, WindowError> {
    let mut changed = Vec::new();
    host.graph_mut().begin_group_with_label("Symbol changed");
    for &(window, chart) in charts {
        let Some(old) = host.graph().chart(chart).map(|state| state.symbol.clone()) else {
            continue;
        };
        if old == symbol {
            continue;
        }
        if let Err(error) = host.set_chart_symbol(chart, symbol.to_owned()) {
            return Err(abandon(host, error.into()));
        }
        changed.push(SymbolChanged { window, chart, old });
    }
    host.graph_mut().end_group();
    Ok(changed)
}

/// A window an edit lays out again: its layout before the edit and after it, without
/// ranges, which stay out of the history (ADR 0066).
struct Relaid {
    key: WindowKey,
    before: Option<ChartLayout>,
    after: Option<ChartLayout>,
}

impl Relaid {
    fn new(key: WindowKey, before: Option<ChartLayout>, after: Option<&ChartLayout>) -> Self {
        Self {
            key,
            before: before.map(without_ranges),
            after: after.cloned().map(without_ranges),
        }
    }
}

/// Records the [`layout_edit`] of `relaid`.
fn record(graph: &mut Graph, relaid: &[Relaid]) {
    graph.app_edit(layout_edit(relaid));
}

/// The app edit that gives each window of `relaid` its layout after, and takes it back to its
/// layout before.
fn layout_edit(relaid: &[Relaid]) -> AppEdit {
    let side = |after: bool| {
        let layouts: Vec<(WindowKey, Option<ChartLayout>)> = relaid
            .iter()
            .map(|window| {
                let layout = if after { &window.after } else { &window.before };
                (window.key, layout.clone())
            })
            .collect();
        edit::encode(&layouts)
    };
    AppEdit {
        apply: side(true),
        take_back: side(false),
    }
}

/// `layout` with every chart showing every row.
fn without_ranges(mut layout: ChartLayout) -> ChartLayout {
    let ids: Vec<ChartId> = layout.charts().iter().map(|&(id, _)| id).collect();
    for id in ids {
        if let Some(chart) = layout.chart_mut(id) {
            chart.range = ChartRange::All;
        }
    }
    layout
}

/// Takes back the graph's open group, which an edit of the windows began, and returns `error`.
fn abandon(host: &mut Host, error: WindowError) -> WindowError {
    // Taking back a group of window and chart edits builds no node, so it can't fail; if it did,
    // the group's edits stay as one step to undo. Every caller records its layout app edit after
    // its fallible edits, so none needs taking back.
    let _taken_back = host.with_factory(|graph, factory| graph.abandon_group(factory));
    error
}

/// Whether the graph's window `window` holds no chart, node or series, so it would show
/// nothing.
fn holds_nothing(graph: &Graph, window: WindowId) -> bool {
    let owner = Owner::Window(window);
    !graph.charts().any(|(_, chart)| chart.window == window)
        && graph.owned_by(owner).is_empty()
        && !graph
            .series_in_order()
            .any(|(_, series)| series.owner == Some(owner))
}

/// Checks that each of `windows` is a window of `graph` and each chart of its layout `graph`'s
/// chart in that window, as `check_workspace` does for a saved graph.
fn fits_graph(graph: &Graph, windows: &[SavedWindow]) -> Result<(), WindowsError> {
    for window in windows {
        let key = window.key;
        if !graph.has_window(WindowId(key)) {
            return Err(WindowsError::NoGraphWindow(key));
        }
        for (chart, _) in window.layout.iter().flat_map(ChartLayout::charts) {
            let in_window = graph
                .chart(chart)
                .is_some_and(|state| state.window == WindowId(key));
            if !in_window {
                return Err(WindowsError::ChartNotInWindow { window: key, chart });
            }
        }
    }
    Ok(())
}

/// What every window's name on the bus starts with.
const PUBLISHER_PREFIX: &str = "window:";

/// The name a window publishes under on the bus, which no plugin id can be (ADR 0012).
fn publisher(key: WindowKey) -> String {
    format!("{PUBLISHER_PREFIX}{}", key.0)
}

/// Publishes the crosshair at `time` of a chart of `link` in the window `key`, for the charts
/// of its group in other windows. A chart in no group shares nothing.
fn publish_crosshair(bus: &Bus, key: WindowKey, link: Option<LinkGroup>, time: Option<Timestamp>) {
    let Some(LinkGroup(group)) = link else {
        return;
    };
    let message = Crosshair {
        source: publisher(key),
        group: Some(group),
        // A linked chart of another symbol follows the time alone.
        at: time.map(|time| CrosshairAt { time, price: None }),
    };
    publish(bus, &message);
}

/// Queues `message` on its topic. A crosshair or symbol dropped because plugins filled the bus
/// is lost; the next pointer move sends the crosshair again.
fn publish<M: TopicMessage>(bus: &Bus, message: &M) {
    if let Ok(bytes) = message.encode() {
        let _full = bus.publish(M::TOPIC, bytes);
    }
}

/// The id of the first chart of `layout`, in reading order.
fn first_chart(layout: &ChartLayout) -> ChartId {
    // A layout always holds a chart: `remove` refuses to take the last one.
    layout.charts().first().map_or(ChartId(0), |&(id, _)| id)
}

/// The crosshairs an input moved: each chart whose crosshair time it set, which charts linked
/// to it follow, and whether the window should draw again.
struct CrosshairMoves {
    changed: bool,
    moved: Vec<(ChartId, Option<Timestamp>)>,
}

/// Give the editor first refusal of a plot press before the view starts panning.
fn drawing_input(
    window: &mut ChartWindow,
    host: &mut Host,
    input: &Input,
    size: LogicalSize<u32>,
) -> bool {
    match input {
        Input::Pointer(event) if event.action == PointerAction::Pressed(Button::Primary) => {
            if let Some((id, _)) = window.chart_at(event.point, size)
                && host.drawing_input(id, input)
            {
                // The editor routes the gesture itself, including its release. Don't leave
                // the panel router waiting for a release it will never see.
                window.panel_state.captured = None;
                window.layout_focus = Some(id);
                return true;
            }
            false
        }
        // A chart the shell is about to show takes no key before it does: Delete would remove a
        // drawing that nobody sees.
        Input::Key(_) => window
            .focus()
            .filter(|&id| window.area(id, size).is_some())
            .is_some_and(|id| host.drawing_input(id, input)),
        Input::Pointer(_) | Input::Wheel(_) | Input::Touch(_) => false,
    }
}

/// Hands a pointer event to the chart under it. The chart it left gets
/// [`PointerAction::Left`], so its crosshair goes and a drag over it ends, and a press makes
/// the chart under the pointer the one keys go to.
fn pointer_input(
    window: &mut ChartWindow,
    graph: &Graph,
    event: &PointerEvent,
    size: LogicalSize<u32>,
) -> Result<CrosshairMoves, DesktopError> {
    let under = match event.action {
        PointerAction::Left => None,
        PointerAction::Moved | PointerAction::Pressed(_) | PointerAction::Released(_) => {
            window.chart_at(event.point, size)
        }
    };
    let mut moves = CrosshairMoves {
        changed: false,
        moved: Vec::new(),
    };
    let under_id = under.map(|(id, _)| id);
    if let Some(left) = window.hovered.filter(|&hovered| Some(hovered) != under_id)
        && let Some(area) = window.area(left, size)
    {
        let leave = Input::Pointer(PointerEvent {
            action: PointerAction::Left,
            ..*event
        });
        moves.changed |= view_input(window, graph, left, &leave, area)?;
        moves.changed |= follow_in_window(window, left, None);
        moves.moved.push((left, None));
    }
    window.hovered = under_id;
    let Some((id, area)) = under else {
        return Ok(moves);
    };
    if matches!(event.action, PointerAction::Pressed(_)) {
        window.layout_focus = Some(id);
    }
    moves.changed |= view_input(window, graph, id, &Input::Pointer(*event), area)?;
    let time = window.crosshair_time(graph, id, area)?;
    moves.changed |= follow_in_window(window, id, time);
    moves.moved.push((id, time));
    Ok(moves)
}

/// The chart a touch goes to: the one a finger is on already, so a pinch stays on one chart
/// even if a finger strays onto another, or else the chart under a finger that touches, which
/// then takes the keys as after a press.
fn touched_chart(
    window: &mut ChartWindow,
    event: &TouchEvent,
    size: LogicalSize<u32>,
) -> Option<ChartId> {
    if let Some((&id, _)) = window.views.iter().find(|(_, view)| view.touched()) {
        return Some(id);
    }
    if event.phase != TouchPhase::Started {
        return None;
    }
    let (id, _) = window.chart_at(event.point, size)?;
    window.layout_focus = Some(id);
    Some(id)
}

/// Hands a wheel, touch or key event to the chart `chart` in a window of `size`. A zoom, a
/// pan or Home moves the view under a resting pointer, so the crosshair of the chart under it
/// may land on another row, and the charts linked to it follow.
fn view_moved(
    window: &mut ChartWindow,
    graph: &Graph,
    chart: ChartId,
    input: &Input,
    size: LogicalSize<u32>,
) -> Result<CrosshairMoves, DesktopError> {
    let Some(area) = window.area(chart, size) else {
        return Ok(CrosshairMoves {
            changed: false,
            moved: Vec::new(),
        });
    };
    let mut moves = CrosshairMoves {
        changed: view_input(window, graph, chart, input, area)?,
        moved: Vec::new(),
    };
    if !moves.changed {
        return Ok(moves);
    }
    let Some(hovered) = window.hovered else {
        return Ok(moves);
    };
    let Some(area) = window.area(hovered, size) else {
        return Ok(moves);
    };
    let time = window.crosshair_time(graph, hovered, area)?;
    moves.changed |= follow_in_window(window, hovered, time);
    moves.moved.push((hovered, time));
    Ok(moves)
}

/// Makes the charts linked to `chart` in `window` follow its crosshair at `time`.
fn follow_in_window(window: &mut ChartWindow, chart: ChartId, time: Option<Timestamp>) -> bool {
    let mut changed = false;
    let linked = window.layout.as_ref().map(|layout| layout.linked(chart));
    for id in linked.into_iter().flatten() {
        if let Some(view) = window.views.get_mut(&id) {
            changed |= view.follow(time);
        }
    }
    changed
}

fn view_input(
    window: &mut ChartWindow,
    graph: &Graph,
    chart: ChartId,
    input: &Input,
    area: Area,
) -> Result<bool, DesktopError> {
    let state = window
        .layout
        .as_mut()
        .and_then(|layout| layout.chart_mut(chart));
    match (window.views.get_mut(&chart), state) {
        (Some(view), Some(state)) => view
            .input_in(graph, (chart, state), input, area)
            .map_err(DesktopError::from),
        (None, _) | (_, None) => Ok(false),
    }
}

/// The area of a whole window of `size`.
fn window_area(size: LogicalSize<u32>) -> Area {
    Size::new(size.width, size.height).area()
}

/// The line a divider is drawn on, from its area with no width or no height.
#[expect(
    clippy::cast_possible_truncation,
    reason = "pixel positions fit an f32 to well under a pixel"
)]
fn divider_line(area: Area) -> [Point; 2] {
    [
        Point::new(area.x.min() as f32, area.y.min() as f32),
        Point::new(area.x.max() as f32, area.y.max() as f32),
    ]
}

/// The divider under `event` in `window` of `size`, when hovering or pressing primary and no
/// chart is shown alone.
fn hit_divider(
    window: &ChartWindow,
    event: &PointerEvent,
    size: LogicalSize<u32>,
) -> Option<(Divider, Direction)> {
    if !matches!(
        event.action,
        PointerAction::Moved | PointerAction::Pressed(Button::Primary)
    ) {
        return None;
    }
    let (whole, Shown::Layout) = window.charts_shown(size)? else {
        return None;
    };
    let layout = window.layout.as_ref()?;
    let divider = layout.divider_at(
        f64::from(event.point.x),
        f64::from(event.point.y),
        whole,
        DIVIDER_TOLERANCE,
    )?;
    Some((divider, split_direction(layout.root(), divider.split)?))
}

/// Continues or finishes an active divider drag in `window`, returning whether the layout
/// redrew and the one layout app edit to record on release if shares changed.
fn drag_divider(
    window: &mut ChartWindow,
    key: WindowKey,
    event: &PointerEvent,
    size: LogicalSize<u32>,
) -> (bool, Option<Relaid>) {
    match event.action {
        PointerAction::Moved => {
            let Some(drag) = window.divider_drag.clone() else {
                return (false, None);
            };
            window.panel_state.cursor = divider_cursor(drag.direction);
            let delta = match drag.direction {
                Direction::LeftToRight => f64::from(event.point.x - drag.start.x),
                Direction::TopToBottom => f64::from(event.point.y - drag.start.y),
            };
            let Some((whole, Shown::Layout)) = window.charts_shown(size) else {
                return (false, None);
            };
            let mut next = drag.before;
            let _moved = next.move_divider(drag.divider, delta, whole, MIN_CHART_SIZE);
            let changed = window.layout.as_ref() != Some(&next);
            if changed {
                window.layout = Some(next);
            }
            (changed, None)
        }
        PointerAction::Released(Button::Primary) | PointerAction::Left => {
            let Some(drag) = window.divider_drag.take() else {
                return (false, None);
            };
            window.panel_state.cursor = if event.action == PointerAction::Left {
                Cursor::Arrow
            } else {
                hit_divider(
                    window,
                    &PointerEvent {
                        action: PointerAction::Moved,
                        ..*event
                    },
                    size,
                )
                .map_or(Cursor::Arrow, |(_, direction)| divider_cursor(direction))
            };
            let commit = finish_divider_drag(window, key, drag);
            (false, commit)
        }
        PointerAction::Pressed(_) | PointerAction::Released(_) => (false, None),
    }
}

/// Finishes any active divider drag on `window` (recording one app edit if shares changed),
/// returning whether a drag was active.
pub(super) fn end_divider_drag(
    window: &mut ChartWindow,
    key: WindowKey,
    graph: &mut Graph,
) -> bool {
    let Some(drag) = window.divider_drag.take() else {
        return false;
    };
    if let Some(relaid) = finish_divider_drag(window, key, drag) {
        record(graph, &[relaid]);
    }
    true
}

/// Returns the one layout app edit to record for a finished `drag` if shares changed.
fn finish_divider_drag(window: &ChartWindow, key: WindowKey, drag: DividerDrag) -> Option<Relaid> {
    let changed = window
        .layout
        .as_ref()
        .is_some_and(|after| *after != drag.before);
    changed.then(|| Relaid::new(key, Some(drag.before), window.layout.as_ref()))
}

/// Sends [`PointerAction::Left`] to any hovered chart in `window` and clears its crosshair.
pub(super) fn clear_hovered_chart(
    window: &mut ChartWindow,
    graph: &Graph,
    event: &PointerEvent,
    size: LogicalSize<u32>,
) -> Result<Option<(ChartId, bool)>, DesktopError> {
    let Some(left) = window.hovered.take() else {
        return Ok(None);
    };
    let mut changed = false;
    if let Some(area) = window.area(left, size) {
        let leave = Input::Pointer(PointerEvent {
            action: PointerAction::Left,
            ..*event
        });
        changed |= view_input(window, graph, left, &leave, area)?;
        changed |= follow_in_window(window, left, None);
    }
    Ok(Some((left, changed)))
}

/// The split direction of split `target` inside `node`, if present.
fn split_direction(node: &LayoutNode, target: SplitId) -> Option<Direction> {
    match node {
        LayoutNode::Chart { .. } => None,
        LayoutNode::Split(split) if split.id == target => Some(split.direction),
        LayoutNode::Split(split) => split
            .children
            .iter()
            .find_map(|child| split_direction(&child.node, target)),
    }
}

const fn divider_cursor(direction: Direction) -> Cursor {
    match direction {
        Direction::LeftToRight => Cursor::ResizeLeftRight,
        Direction::TopToBottom => Cursor::ResizeUpDown,
    }
}

#[cfg(test)]
mod tests;
