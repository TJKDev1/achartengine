//! Several windows on one host: which windows are open, the charts each lays out, which chart
//! has the keyboard, and the crosshair and symbol that linked charts share across windows
//! (#131, ADR 0058).

use std::collections::BTreeMap;
use std::fmt;

use achart_abi::bus::{Crosshair, CrosshairAt, SymbolChange, TopicMessage};
use achart_core::{Graph, Timestamp};
use achart_draw::input::{Input, PointerAction, PointerEvent};
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Length, Paint, Point, Stroke};
use achart_host::{Bus, Listener};
use achart_view::{
    Area, Chart, ChartId, ChartLayout, ChartLayoutError, Direction, LinkGroup, Place,
};
use winit::dpi::PhysicalSize;

use crate::DesktopError;
use crate::chart::{ChartView, window_area};

const DIVIDER_STROKE: Stroke = Stroke {
    color: Paint::Token(ColorToken::Border),
    width: Length::Token(LengthToken::ThinLineWidth),
};

/// Names a window of [`Windows`]. Keys aren't handed out again while the `Windows` lives, so
/// a key of a closed window never names a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowKey(pub u64);

/// Where [`Windows::move_chart`] puts a chart in the window it moves to: beside the chart
/// `next_to`, as [`ChartLayout::split`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Beside {
    /// The chart of the target window the moved chart goes beside.
    pub next_to: ChartId,
    /// Side by side or one above the other.
    pub direction: Direction,
    /// Before `next_to` or after it.
    pub place: Place,
}

/// What [`Windows::move_chart`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moved {
    /// The chart's id in the window it moved to. Ids belong to a window's layout, so it gets
    /// a new one.
    pub chart: ChartId,
    /// The window it came from, if that closed because the chart was its only one.
    pub closed: Option<WindowKey>,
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
    pub old: Option<String>,
}

/// Why a window couldn't be changed. The windows are left as they were.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowError {
    /// No window is open with this key.
    NoSuchWindow(WindowKey),
    /// A chart moves between two windows, and this is both.
    SameWindow(WindowKey),
    /// The window's layout refused the edit, or has no such chart.
    Layout(ChartLayoutError),
}

impl fmt::Display for WindowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchWindow(WindowKey(key)) => write!(f, "no window {key} is open"),
            Self::SameWindow(WindowKey(key)) => {
                write!(f, "window {key} is where the chart is already")
            }
            Self::Layout(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for WindowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Layout(error) => Some(error),
            Self::NoSuchWindow(_) | Self::SameWindow(_) => None,
        }
    }
}

impl From<ChartLayoutError> for WindowError {
    fn from(error: ChartLayoutError) -> Self {
        Self::Layout(error)
    }
}

/// The windows of an app on one [`Host`](crate::Host): each lays out its charts in a
/// [`ChartLayout`] and draws them from the one graph, so a second window showing the same data
/// costs no second source or plugin.
///
/// Each window keeps its own charts, with their viewports, and its own focus: keys go to the
/// chart last clicked in that window, the pointer and the wheel to the chart under them.
/// [`focused`](Self::focused) says which window has the keyboard.
///
/// Charts in one [`LinkGroup`] follow each other's crosshair and symbol in every window. In
/// the window where the pointer moves, the other charts of its group follow directly, and the
/// crosshair goes out on the bus as a [`Crosshair`] on `crosshair.1` (ADR 0052), as a symbol
/// change goes out on `symbol.1`. [`receive`](Self::receive) applies what the bus delivered
/// to the other windows, including what plugins published. Each window publishes as
/// `window:<key>` and skips its own messages.
///
/// Like the charts, the windows are app state the journal doesn't record (DESIGN §4.1).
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
}

/// One window's charts: their layout and what each draws.
#[derive(Clone, Debug)]
pub struct ChartWindow {
    // Invariant: `views` has a view for each chart of `layout` and no other, and `focus` and
    // `hovered` name charts of `layout`.
    /// Where the charts are, and the link group and symbol of each.
    layout: ChartLayout,
    /// What each chart plots, and its viewport and pointer.
    views: BTreeMap<ChartId, ChartView>,
    /// The chart keys go to.
    focus: ChartId,
    /// The chart under the pointer, while the pointer is over the window.
    hovered: Option<ChartId>,
}

impl ChartWindow {
    /// The window's layout, with each chart's link group and symbol.
    #[must_use]
    pub fn layout(&self) -> &ChartLayout {
        &self.layout
    }

    /// What the chart `chart` draws.
    #[must_use]
    pub fn view(&self, chart: ChartId) -> Option<&ChartView> {
        self.views.get(&chart)
    }

    /// The chart keys go to: the one last clicked, or the first chart.
    #[must_use]
    pub fn focus(&self) -> ChartId {
        self.focus
    }

    fn single(view: ChartView, chart: Chart) -> Self {
        let layout = ChartLayout::single(chart);
        let id = first_chart(&layout);
        Self {
            layout,
            views: BTreeMap::from([(id, view)]),
            focus: id,
            hovered: None,
        }
    }

    /// The chart's area in a window of `size`.
    fn area(&self, chart: ChartId, size: PhysicalSize<u32>) -> Option<Area> {
        self.layout
            .areas(window_area(size))
            .into_iter()
            .find(|&(id, _)| id == chart)
            .map(|(_, area)| area)
    }

    /// Takes the chart `chart` out of the layout, with its view.
    fn take(&mut self, chart: ChartId) -> Result<(Chart, ChartView), WindowError> {
        let view = self
            .views
            .get(&chart)
            .cloned()
            .ok_or(ChartLayoutError::NoSuchChart(chart))?;
        let state = self.layout.remove(chart)?;
        self.views.remove(&chart);
        if self.focus == chart {
            self.focus = first_chart(&self.layout);
        }
        Ok((state, view))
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
        self.layout.chart(chart).and_then(|state| state.link)
    }

    /// The chart under `point` in a window of `size`, with its area.
    fn chart_at(&self, point: Point, size: PhysicalSize<u32>) -> Option<(ChartId, Area)> {
        let (x, y) = (f64::from(point.x), f64::from(point.y));
        let id = self.layout.chart_at(x, y, window_area(size))?;
        Some((id, self.area(id, size)?))
    }
}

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
        }
    }

    /// Opens a window of one chart, which draws `view`, and returns its key. `chart` holds the
    /// chart's link group and symbol, which linking reads. The view keeps the viewport the
    /// window draws; the layout's viewport and panes are for when windows are saved (#243).
    pub fn open(&mut self, view: ChartView, chart: Chart) -> WindowKey {
        let key = WindowKey(self.next_key);
        self.next_key = self.next_key.saturating_add(1);
        self.open.insert(key, ChartWindow::single(view, chart));
        key
    }

    /// Closes the window `key`, with its charts, and says whether it was open. If the pointer
    /// was on a linked chart, the charts linked to it in other windows stop following it.
    pub fn close(&mut self, key: WindowKey) -> bool {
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

    /// The window with the keyboard, or `None` while another app has it.
    #[must_use]
    pub fn focused(&self) -> Option<WindowKey> {
        self.focused
    }

    /// Records that the window `key` got the keyboard, or lost it.
    pub fn set_focused(&mut self, key: WindowKey, focused: bool) {
        if focused && self.open.contains_key(&key) {
            self.focused = Some(key);
        } else if self.focused == Some(key) {
            self.focused = None;
        }
    }

    /// Moves the chart `chart` from the window `from` to the window `to`, beside a chart
    /// there, with its view and its link group and symbol. If it was the only chart of `from`,
    /// that window closes, since a window needs a chart to show anything.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if either window isn't open, [`WindowError::SameWindow`]
    /// if they are one window, and [`WindowError::Layout`] if a window has no such chart or
    /// the target's layout refuses it, as when it would be too deep.
    pub fn move_chart(
        &mut self,
        from: WindowKey,
        chart: ChartId,
        to: WindowKey,
        beside: Beside,
    ) -> Result<Moved, WindowError> {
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
        let last = source.layout.charts().len() == 1;
        // The pointer stays over `from`, so the crosshair it drew on the chart goes.
        let left = source.let_go(chart);
        let (state, mut view) = if last {
            take_only(&source, chart)?
        } else {
            source.take(chart)?
        };
        let id = target
            .layout
            .split(beside.next_to, beside.direction, beside.place, state)?;
        view.forget_pointer();
        target.views.insert(id, view);
        // Both edits worked on copies, so a refusal leaves the windows as they were.
        self.open.insert(to, target);
        let closed = if last {
            self.remove(from);
            Some(from)
        } else {
            self.open.insert(from, source);
            None
        };
        publish_crosshair(&self.bus, from, left, None);
        Ok(Moved { chart: id, closed })
    }

    /// Acts on `input` in the window `key`, of `size`, and says whether the window should
    /// draw again. Other windows may have changed too, once the bus delivers the crosshair
    /// this publishes and [`receive`](Self::receive) applies it.
    ///
    /// # Errors
    ///
    /// As [`ChartView::input`].
    pub fn input(
        &mut self,
        graph: &Graph,
        key: WindowKey,
        input: &Input,
        size: PhysicalSize<u32>,
    ) -> Result<bool, DesktopError> {
        let Some(window) = self.open.get_mut(&key) else {
            return Ok(false);
        };
        let moves = match input {
            Input::Pointer(event) => pointer_input(window, graph, event, size)?,
            Input::Wheel(event) => {
                let Some((id, _)) = window.chart_at(event.point, size) else {
                    return Ok(false);
                };
                view_moved(window, graph, id, input, size)?
            }
            Input::Key(_) | Input::Touch(_) => {
                view_moved(window, graph, window.focus, input, size)?
            }
        };
        for (chart, time) in moves.moved {
            self.share_crosshair(key, chart, time);
        }
        Ok(moves.changed)
    }

    /// Sets the symbol of the chart `chart` in the window `key`, and of every chart linked to
    /// it in any window, and returns those whose symbol changed. The other windows' charts
    /// change once the bus delivers the change and [`receive`](Self::receive) applies it, and
    /// [`receive`](Self::receive) returns them.
    ///
    /// # Errors
    ///
    /// [`WindowError::NoSuchWindow`] if the window isn't open, and [`WindowError::Layout`] if
    /// it has no such chart.
    pub fn set_symbol(
        &mut self,
        key: WindowKey,
        chart: ChartId,
        symbol: &str,
    ) -> Result<Vec<SymbolChanged>, WindowError> {
        let window = self
            .open
            .get_mut(&key)
            .ok_or(WindowError::NoSuchWindow(key))?;
        let changed = window.layout.set_symbol(chart, Some(symbol))?;
        let link = window.layout.chart(chart).and_then(|state| state.link);
        if let Some(LinkGroup(group)) = link {
            let message = SymbolChange {
                source: publisher(key),
                group: Some(group),
                symbol: symbol.into(),
            };
            publish(&self.bus, &message);
        }
        Ok(symbol_changes(key, changed))
    }

    /// Applies the crosshairs and symbols the bus delivered since the last call to the charts
    /// of their link group, in every window but the one that published them. Returns whether
    /// a window should draw again, and each chart whose symbol changed.
    ///
    /// A message that doesn't decode is skipped: a plugin with the `bus` permission can publish
    /// anything on the topics.
    pub fn receive(&mut self) -> (bool, Vec<SymbolChanged>) {
        let mut changed = false;
        for delivered in self.crosshairs.take() {
            if let Ok(crosshair) = Crosshair::decode(&delivered.message) {
                changed |= self.follow_crosshair(&crosshair);
            }
        }
        let mut symbols = Vec::new();
        for delivered in self.symbols.take() {
            if let Ok(change) = SymbolChange::decode(&delivered.message) {
                symbols.extend(self.follow_symbol(&change));
            }
        }
        (changed || !symbols.is_empty(), symbols)
    }

    /// The draw list for the window `key`, of `size`: each chart in its area, and a line on
    /// each divider between them. Empty if the window isn't open.
    ///
    /// # Errors
    ///
    /// As [`ChartView::draw`].
    pub fn draw(
        &self,
        graph: &Graph,
        key: WindowKey,
        size: PhysicalSize<u32>,
    ) -> Result<Vec<Command>, DesktopError> {
        let Some(window) = self.open.get(&key) else {
            return Ok(Vec::new());
        };
        let whole = window_area(size);
        let mut commands = Vec::new();
        for (id, area) in window.layout.areas(whole) {
            if let Some(view) = window.views.get(&id) {
                commands.extend(view.draw_in(graph, area)?);
            }
        }
        let lines: Vec<[Point; 2]> = window
            .layout
            .dividers(whole)
            .into_iter()
            .map(|(_, line)| divider_line(line))
            .collect();
        if !lines.is_empty() {
            commands.push(Command::Segments {
                stroke: DIVIDER_STROKE,
                segments: lines,
            });
        }
        Ok(commands)
    }

    /// Publishes the crosshair of the chart `chart` in the window `key`, if it's in a link
    /// group, after the window's own linked charts followed it.
    fn share_crosshair(&self, key: WindowKey, chart: ChartId, time: Option<Timestamp>) {
        let link = self
            .open
            .get(&key)
            .and_then(|window| window.layout.chart(chart))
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
            for id in window.layout.charts_in(group) {
                if let Some(view) = window.views.get_mut(&id) {
                    changed |= view.follow(time);
                }
            }
        }
        changed
    }

    fn follow_symbol(&mut self, change: &SymbolChange) -> Vec<SymbolChanged> {
        let Some(group) = change.group.map(LinkGroup) else {
            return Vec::new();
        };
        let mut symbols = Vec::new();
        for (&key, window) in &mut self.open {
            if publisher(key) == change.source {
                continue;
            }
            // `set_symbol` sets it on the chart's whole group, so one chart of it is enough.
            let Some(&first) = window.layout.charts_in(group).first() else {
                continue;
            };
            if let Ok(changed) = window.layout.set_symbol(first, Some(&change.symbol)) {
                symbols.extend(symbol_changes(key, changed));
            }
        }
        symbols
    }
}

/// The name a window publishes under on the bus, which no plugin id can be (ADR 0012).
fn publisher(key: WindowKey) -> String {
    format!("window:{}", key.0)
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

fn symbol_changes(key: WindowKey, changed: Vec<(ChartId, Option<String>)>) -> Vec<SymbolChanged> {
    changed
        .into_iter()
        .map(|(chart, old)| SymbolChanged {
            window: key,
            chart,
            old,
        })
        .collect()
}

/// The id of the first chart of `layout`, in reading order.
fn first_chart(layout: &ChartLayout) -> ChartId {
    // A layout always holds a chart: `remove` refuses to take the last one.
    layout.charts().first().map_or(ChartId(0), |&(id, _)| id)
}

/// A copy of the chart `chart` of a window whose only chart it is, with its view.
/// `ChartLayout::remove` refuses to take out a layout's last chart.
fn take_only(window: &ChartWindow, chart: ChartId) -> Result<(Chart, ChartView), WindowError> {
    let state = window
        .layout
        .chart(chart)
        .cloned()
        .ok_or(ChartLayoutError::NoSuchChart(chart))?;
    let view = window
        .views
        .get(&chart)
        .cloned()
        .ok_or(ChartLayoutError::NoSuchChart(chart))?;
    Ok((state, view))
}

/// The crosshairs an input moved: each chart whose crosshair time it set, which charts linked
/// to it follow, and whether the window should draw again.
struct CrosshairMoves {
    changed: bool,
    moved: Vec<(ChartId, Option<Timestamp>)>,
}

/// Hands a pointer event to the chart under it. The chart it left gets
/// [`PointerAction::Left`], so its crosshair goes and a drag over it ends, and a press makes
/// the chart under the pointer the one keys go to.
fn pointer_input(
    window: &mut ChartWindow,
    graph: &Graph,
    event: &PointerEvent,
    size: PhysicalSize<u32>,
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
        window.focus = id;
    }
    moves.changed |= view_input(window, graph, id, &Input::Pointer(*event), area)?;
    let time = match window.views.get(&id) {
        Some(view) => view.crosshair_time(graph, area)?,
        None => None,
    };
    moves.changed |= follow_in_window(window, id, time);
    moves.moved.push((id, time));
    Ok(moves)
}

/// Hands a wheel or key event to the chart `chart` in a window of `size`. A zoom or Home moves the view
/// under a resting pointer, so the crosshair of the chart under it may land on another row, and
/// the charts linked to it follow.
fn view_moved(
    window: &mut ChartWindow,
    graph: &Graph,
    chart: ChartId,
    input: &Input,
    size: PhysicalSize<u32>,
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
    let time = match (window.views.get(&hovered), window.area(hovered, size)) {
        (Some(view), Some(area)) => view.crosshair_time(graph, area)?,
        (None, _) | (_, None) => return Ok(moves),
    };
    moves.changed |= follow_in_window(window, hovered, time);
    moves.moved.push((hovered, time));
    Ok(moves)
}

/// Makes the charts linked to `chart` in `window` follow its crosshair at `time`.
fn follow_in_window(window: &mut ChartWindow, chart: ChartId, time: Option<Timestamp>) -> bool {
    let mut changed = false;
    for id in window.layout.linked(chart) {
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
    match window.views.get_mut(&chart) {
        Some(view) => view.input_in(graph, input, area),
        None => Ok(false),
    }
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

#[cfg(test)]
mod tests;
