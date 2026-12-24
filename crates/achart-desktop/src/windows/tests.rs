use std::collections::BTreeMap;
use std::error::Error as _;

use achart_abi::bus::{Crosshair, CrosshairAt, SymbolChange, TopicMessage};
use achart_chart::testing::{self, Kinds, key, pointer, touch, wheel};
use achart_chart::{ChartView, GridLines, SeriesInstances};
use achart_core::{
    AppEdit, AxisId, ChartError, Drawing, DrawingPlacement, NodeId, Owner, PaneId, SeriesId,
    Timestamp, Walked, WindowId,
};
use achart_draw::input::{Button, Input, Key, KeyState, NamedKey, PointerAction, TouchPhase};
use achart_draw::theme::ColorToken;
use achart_draw::{Command, Paint};
use achart_host::Bus;
use achart_view::{
    Chart, ChartId, ChartLayoutError, ChartRange, Direction, LinkGroup, PaneLayout, Place,
};
use winit::dpi::LogicalSize;

use super::{NewChart, SymbolChanged, WindowError, WindowKey, Windows};
use crate::YourDefaults;
use crate::host::tests::cached_host;
use crate::storage::FileStorage;
use crate::tests::{deliver_all, empty_folder};
use crate::{
    FramePosition, FrameSize, Host, MAX_WINDOW_KEY, SavedTheme, SavedWindow, StackError,
    WindowFrame, WindowsError, check_windows,
};
use achart_view::Beside;

mod range;

/// A window of two charts side by side, each 248 pixels wide, as the chart tests' window is.
const TWO: LogicalSize<u32> = LogicalSize::new(496, 148);
/// A window of one chart.
const ONE: LogicalSize<u32> = LogicalSize::new(248, 148);

/// A chart in `link`, for the layout.
fn chart(link: Option<u64>) -> Chart {
    Chart {
        range: ChartRange::All,
        panes: PaneLayout::default(),
        link: link.map(LinkGroup),
    }
}

/// A new chart in `link`, with no symbol or timeframe.
fn new_chart(link: Option<u64>) -> NewChart {
    NewChart {
        view: ChartView::new(),
        chart: chart(link),
        symbol: String::new(),
        timeframe: String::new(),
    }
}

/// A host with a source of ten rows, and the windows of an app on it.
struct App {
    host: Host,
    windows: Windows,
    rows: NodeId,
    bus: Bus,
}

impl App {
    /// The rows stepped once if `stepped`, so the charts have rows to draw, and no window.
    fn new(test: &str, stepped: bool) -> Self {
        let folder = empty_folder(test);
        let mut host = cached_host(
            1,
            FileStorage::new(&folder, 1000),
            FileStorage::new(folder.with_extension("catalogs"), 1000),
        );
        let times = (0..10).map(|row| row * 10).collect();
        let rows = testing::rows(host.graph_mut(), times).unwrap();
        if stepped {
            host.graph_mut().step(Timestamp(0)).unwrap();
        }
        let windows = Windows::new(host.bus());
        let bus = host.bus().clone();
        Self {
            host,
            windows,
            rows,
            bus,
        }
    }

    /// Opens a window of a chart in `link`, with a line of the rows' `close` on it.
    fn open(&mut self, link: Option<u64>) -> WindowKey {
        let (key, chart) = self.windows.open(&mut self.host, new_chart(link)).unwrap();
        self.line_on(chart);
        key
    }

    /// Puts a line of the rows' `close` on the graph's chart `chart`.
    fn line_on(&mut self, chart: ChartId) {
        let line = testing::line(self.rows, "close", chart);
        self.host.graph_mut().add_series(line).unwrap();
    }

    /// Opens two windows of a chart in `link` each, and moves the second's chart to the right
    /// of the first's, which closes the second window. Returns the first.
    fn two_charts(&mut self, link: Option<u64>) -> WindowKey {
        let left = self.open(link);
        let right = self.open(link);
        let to = right_of(self.first(left));
        let chart = self.first(right);
        self.move_chart(chart, left, to).unwrap();
        left
    }

    fn move_chart(
        &mut self,
        chart: ChartId,
        to: WindowKey,
        beside: Beside,
    ) -> Result<Option<WindowKey>, WindowError> {
        self.windows.move_chart(&mut self.host, chart, to, beside)
    }

    fn input(&mut self, key: WindowKey, input: &Input, size: LogicalSize<u32>) -> bool {
        self.windows
            .input(&mut self.host, key, input, size)
            .unwrap()
            .redraw
    }

    /// Delivers the bus and applies what it held to the windows.
    fn receive(&mut self) -> (bool, Vec<SymbolChanged>) {
        deliver_all(&self.bus);
        self.windows.receive(&mut self.host, &mut |_, _| {})
    }

    /// The draw list for the window `key` of `size`, with the series of the charts it shows
    /// ready, as an app draws it.
    fn draw(&mut self, key: WindowKey, size: LogicalSize<u32>) -> Vec<Command> {
        draw(&mut self.windows, &mut self.host, key, size)
    }

    /// The first chart of the window `key`.
    fn first(&self, key: WindowKey) -> ChartId {
        first(&self.windows, key)
    }

    /// The charts of the window `key`, in reading order.
    fn charts(&self, key: WindowKey) -> Vec<ChartId> {
        charts(&self.windows, key)
    }

    /// The range of the chart `chart` of the window `key`.
    fn range(&self, key: WindowKey, chart: ChartId) -> ChartRange {
        let window = self.windows.window(key).unwrap();
        window.layout().unwrap().chart(chart).unwrap().range
    }

    /// How many nanoseconds `range` shows of the chart `chart` of the window `key`, on a plot of
    /// some fixed size.
    fn width_of(&self, key: WindowKey, chart: ChartId, range: ChartRange) -> i64 {
        let window = self.windows.window(key).unwrap();
        let state = window.layout().unwrap().chart(chart).unwrap().clone();
        let area = achart_chart::Size::new(200, 300).area();
        let shown = window
            .view(chart)
            .unwrap()
            .viewport(self.host.graph(), (chart, &Chart { range, ..state }), area)
            .unwrap();
        shown.end().0 - shown.start().0
    }

    /// The panes of the chart `chart` of the window `key`.
    fn panes(&self, key: WindowKey, chart: ChartId) -> PaneLayout {
        let layout = self.windows.window(key).unwrap().layout().unwrap();
        layout.chart(chart).unwrap().panes.clone()
    }

    /// Sets the panes of the chart `chart` of the window `key`, and returns whether they changed.
    fn set_panes(&mut self, key: WindowKey, chart: ChartId, panes: &PaneLayout) -> bool {
        self.windows
            .set_panes(&mut self.host, key, chart, panes.clone())
            .unwrap()
    }

    /// Puts a line of the rows' `half` on the pane and the axis `on` of the chart `chart`.
    fn line_in(&mut self, chart: ChartId, on: (PaneId, AxisId)) -> SeriesId {
        let mut line = testing::line(self.rows, "half", chart);
        (line.placements[0].pane, line.placements[0].axis) = on;
        self.host.graph_mut().add_series(line).unwrap()
    }

    /// Undoes the latest step, and lays the windows out again.
    fn undo(&mut self) -> Vec<Vec<u8>> {
        let walked = self.host.undo().unwrap();
        self.walked(walked)
    }

    /// Redoes the latest undone step, and lays the windows out again.
    fn redo(&mut self) -> Vec<Vec<u8>> {
        let walked = self.host.redo().unwrap();
        self.walked(walked)
    }

    fn walked(&mut self, walked: Walked) -> Vec<Vec<u8>> {
        let Walked::Step { app_edits, .. } = walked else {
            panic!("nothing to walk");
        };
        self.windows
            .walked(self.host.graph(), &app_edits, |_, _, _| ChartView::new())
    }

    /// The symbol the graph keeps for the chart `chart`.
    fn symbol(&self, chart: ChartId) -> String {
        self.host.graph().chart(chart).unwrap().symbol.clone()
    }
}

/// The draw list for the window `key` of `size`, with the series of the charts it shows ready,
/// as an app draws it.
pub(super) fn draw(
    windows: &mut Windows,
    host: &mut Host,
    key: WindowKey,
    size: LogicalSize<u32>,
) -> Vec<Command> {
    let mut series = SeriesInstances::new();
    series.before_frame(host.graph_mut(), &mut Kinds, &windows.shown_charts(key));
    windows.draw(host.graph(), &mut series, key, size).unwrap()
}

/// The first chart of the window `key`.
fn first(windows: &Windows, key: WindowKey) -> ChartId {
    windows.window(key).unwrap().layout().unwrap().charts()[0].0
}

/// The charts of the window `key`, in reading order.
fn charts(windows: &Windows, key: WindowKey) -> Vec<ChartId> {
    let layout = windows.window(key).unwrap().layout();
    layout
        .iter()
        .flat_map(|layout| layout.charts())
        .map(|(id, _)| id)
        .collect()
}

fn right_of(next_to: ChartId) -> Beside {
    Beside {
        next_to,
        direction: Direction::LeftToRight,
        place: Place::After,
    }
}

/// How many lines the draw list draws in the colour `token`.
fn lines_in(commands: &[Command], token: ColorToken) -> usize {
    commands
        .iter()
        .map(|command| {
            if let Command::Segments { stroke, segments } = command
                && stroke.color == Paint::Token(token)
            {
                segments.len()
            } else {
                0
            }
        })
        .sum()
}

fn crosshair_lines(commands: &[Command]) -> usize {
    lines_in(commands, ColorToken::Crosshair)
}

fn divider_lines(commands: &[Command]) -> usize {
    lines_in(commands, ColorToken::Border)
}

#[test]
fn a_chart_s_grid_turns_off_alone_and_stays_off_in_an_export() {
    let mut app = App::new("windows-grid", true);
    let key = app.two_charts(None);
    let [left, right] = app.charts(key)[..] else {
        panic!("two charts");
    };
    let both = lines_in(&app.draw(key, ONE), ColorToken::Grid);
    let view = app.windows.view_mut(key, left).unwrap();
    let off = GridLines {
        horizontal: false,
        vertical: false,
    };
    assert!(view.set_grid_lines(off), "a change");
    let one = lines_in(&app.draw(key, ONE), ColorToken::Grid);
    assert!(0 < one && one < both, "{one} of {both} lines are left");

    let lines_of = |chart| {
        let (view, ..) = app.windows.export_view(key, chart).unwrap();
        view.grid_lines()
    };
    assert_eq!(lines_of(left), off, "the export of the left chart");
    assert_eq!(lines_of(right), GridLines::default(), "and of the right");

    let missing = ChartId(u64::MAX);
    assert!(app.windows.view_mut(key, missing).is_none(), "no chart");
    app.windows.close(&mut app.host, key);
    assert!(app.windows.view_mut(key, left).is_none(), "a closed window");
}

#[test]
fn a_chart_s_panes_change_in_one_step_with_what_the_app_adds() {
    let mut app = App::new("windows-set-panes", true);
    let key = app.open(None);
    let chart = app.first(key);
    let before = app.panes(key, chart);
    let mut with_volume = before.clone();
    let (pane, axis) = with_volume.add_pane(1, 0.5).unwrap();

    app.host.graph_mut().begin_group();
    assert!(
        app.set_panes(key, chart, &with_volume),
        "adding a pane is a change"
    );
    let volume = app.line_in(chart, (pane, axis));
    app.host.graph_mut().end_group();
    assert_eq!(app.panes(key, chart), with_volume);
    app.undo();
    assert_eq!(
        app.panes(key, chart),
        before,
        "one undo takes back the pane"
    );
    assert!(app.host.graph().series(volume).is_none(), "and its series");
    app.redo();
    assert_eq!(app.panes(key, chart), with_volume, "a redo brings it back");
}

#[test]
fn abandoning_the_app_s_group_restores_the_panes() {
    let mut app = App::new("windows-abandon-panes", true);
    let key = app.open(None);
    let chart = app.first(key);
    let one = app.panes(key, chart);
    let mut two = one.clone();
    let lower = two.add_pane(1, 0.5).unwrap();
    assert!(app.set_panes(key, chart, &two));
    let line = app.line_in(chart, lower);

    app.host.graph_mut().begin_group();
    assert!(app.set_panes(key, chart, &one));
    let mut other = one.clone();
    other.add_pane(0, 2.0).unwrap();
    assert!(app.set_panes(key, chart, &other));
    let walked = app
        .host
        .with_factory(|graph, factory| graph.abandon_group(factory));
    app.walked(walked.unwrap());
    assert_eq!(app.panes(key, chart), two);
    let placed = &app.host.graph().series(line).unwrap().placements;
    assert_eq!(placed.len(), 1, "the line is back in its pane");
}

#[test]
fn removed_panes_take_their_series_and_drawings_until_an_undo() {
    let mut app = App::new("windows-remove-panes", true);
    let key = app.open(None);
    let chart = app.first(key);
    let one = app.panes(key, chart);
    let mut three = one.clone();
    let lower = three.add_pane(1, 0.5).unwrap();
    let lowest = three.add_pane(2, 0.5).unwrap();
    assert!(app.set_panes(key, chart, &three));
    for (pane, axis) in [lower, lowest] {
        app.line_in(chart, (pane, axis));
        let placement = DrawingPlacement {
            chart,
            pane,
            axis: None,
        };
        let drawing = Drawing {
            tool: "trendline".into(),
            state: Vec::new(),
            placement,
        };
        app.host.graph_mut().add_drawing(drawing).unwrap();
    }
    app.draw(key, ONE);
    app.input(key, &wheel(1.0, 100.0), ONE);
    let zoomed = app.range(key, chart);
    assert_ne!(zoomed, ChartRange::All);

    // The panes, and how many series and drawings are in the two lower ones.
    let shown = |app: &App| {
        let graph = app.host.graph();
        let series = [lower, lowest].map(|(pane, _)| graph.series_in_pane(chart, pane).count());
        (app.panes(key, chart), series, graph.drawings().count())
    };
    assert!(app.set_panes(key, chart, &one));
    assert_eq!(shown(&app), (one.clone(), [0, 0], 0), "all go");
    app.undo();
    assert_eq!(shown(&app), (three, [1, 1], 2), "one undo restores all");
    app.redo();
    assert_eq!(shown(&app), (one, [0, 0], 0), "a redo removes all again");
    assert_eq!(app.range(key, chart), zoomed, "the chart stays zoomed");
}

#[test]
fn setting_the_panes_a_chart_has_changes_nothing() {
    let mut app = App::new("windows-same-panes", false);
    let key = app.open(None);
    let chart = app.first(key);
    // Adding a pane and removing it leaves the same panes, but the next pane gets another id.
    let mut same = app.panes(key, chart);
    let (pane, _) = same.add_pane(1, 0.5).unwrap();
    same.remove_pane(pane).unwrap();
    assert_ne!(same, app.panes(key, chart));
    assert!(!app.set_panes(key, chart, &same));
    app.undo();
    let series = app.host.graph().series_in_pane(chart, PaneId(0)).count();
    assert_eq!(series, 0, "the last step is still the chart's line");
}

#[test]
fn panes_set_during_a_divider_drag_leave_the_drag_its_own_step() {
    let mut app = App::new("windows-set-panes-drag", true);
    let key = app.two_charts(None);
    let chart = app.first(key);
    let area = |app: &App| {
        let window = app.windows.window(key).unwrap();
        window.area(chart, TWO).unwrap()
    };
    let start = area(&app);
    app.input(
        key,
        &pointer(PointerAction::Pressed(Button::Primary), 248.0, 60.0),
        TWO,
    );
    app.input(key, &pointer(PointerAction::Moved, 278.0, 60.0), TWO);
    let dragged = area(&app);
    assert!(dragged.x.max() > start.x.max(), "the divider moves");

    let mut panes = app.panes(key, chart);
    panes.add_pane(1, 0.5).unwrap();
    assert!(app.set_panes(key, chart, &panes));
    app.input(key, &pointer(PointerAction::Moved, 298.0, 60.0), TWO);
    assert_eq!(area(&app), dragged, "the drag has ended");
    app.undo();
    assert_eq!(app.panes(key, chart), PaneLayout::default());
    assert_eq!(area(&app), dragged, "the first undo takes back the panes");
    app.undo();
    assert_eq!(area(&app), start, "and the second the drag");
}

#[test]
fn panes_are_refused_for_a_chart_the_window_lacks() {
    let mut app = App::new("windows-set-panes-refused", false);
    let (key, other) = (app.open(None), app.open(None));
    let chart = app.first(other);
    let undo = app.host.graph().undo_label().map(str::to_owned);
    let mut panes = PaneLayout::default();
    panes.add_pane(1, 1.0).unwrap();
    assert!(matches!(
        app.windows.set_panes(&mut app.host, key, chart, panes.clone()),
        Err(WindowError::Layout(ChartLayoutError::NoSuchChart(missing))) if missing == chart
    ));
    let closed = WindowKey(99);
    assert!(matches!(
        app.windows.set_panes(&mut app.host, closed, chart, panes.clone()),
        Err(WindowError::NoSuchWindow(missing)) if missing == closed
    ));
    assert_eq!(app.panes(other, chart), PaneLayout::default());
    assert_eq!(app.host.graph().undo_label().map(str::to_owned), undo);
    // The app can also remove a chart from the graph alone.
    app.host.graph_mut().remove_chart(chart).unwrap();
    assert!(matches!(
        app.windows.set_panes(&mut app.host, other, chart, panes),
        Err(WindowError::Layout(ChartLayoutError::NoSuchChart(missing))) if missing == chart
    ));
    assert_eq!(app.panes(other, chart), PaneLayout::default());
}

#[test]
fn windows_open_and_close_and_keys_are_not_reused() {
    let mut app = App::new("windows-keys", false);
    let a = app.open(None);
    let b = app.open(None);
    assert_ne!(a, b, "two windows");
    assert_eq!(app.windows.keys(), vec![a, b]);
    assert!(app.windows.close(&mut app.host, a), "an open window closes");
    assert!(!app.windows.close(&mut app.host, a), "a closed window");
    assert!(app.windows.window(a).is_none(), "a closed window is gone");
    let c = app.open(None);
    assert!(c != a && c != b, "a new window gets a new key: {c:?}");
    assert_eq!(app.windows.keys(), vec![b, c]);
}

#[test]
fn a_window_and_its_chart_are_the_graph_s() {
    let mut app = App::new("windows-graph", false);
    let new = NewChart {
        symbol: "BTC".into(),
        timeframe: "1h".into(),
        ..new_chart(Some(3))
    };
    let (key, chart) = app.windows.open(&mut app.host, new).unwrap();
    let graph = app.host.graph();
    assert!(graph.has_window(WindowId(key.0)), "the window");
    let state = graph.chart(chart).unwrap();
    assert_eq!(
        (
            state.window,
            state.symbol.as_str(),
            state.timeframe.as_str()
        ),
        (WindowId(key.0), "BTC", "1h"),
        "the chart, in it"
    );
    assert_eq!(app.windows.shown_charts(key), [chart]);
    let link = app
        .windows
        .window(key)
        .unwrap()
        .layout()
        .unwrap()
        .chart(chart);
    assert_eq!(link.map(|state| state.link), Some(Some(LinkGroup(3))));
    assert!(
        app.windows.shown_charts(WindowKey(99)).is_empty(),
        "no such window"
    );
}

#[test]
fn open_skips_the_keys_of_the_graph_s_windows() {
    let mut app = App::new("windows-skip-keys", false);
    assert!(app.host.graph_mut().add_window(WindowId(0)));
    assert!(app.host.graph_mut().add_window(WindowId(2)));
    let first = app.open(None);
    let second = app.open(None);
    assert_eq!([first, second], [WindowKey(1), WindowKey(3)]);
}

#[test]
fn opening_a_window_is_one_undo_step() {
    let mut app = App::new("windows-undo-open", false);
    let a = app.open(None);
    let (b, chart) = app.windows.open(&mut app.host, new_chart(None)).unwrap();
    assert_eq!(app.undo(), Vec::<Vec<u8>>::new(), "no edit of the app's");
    assert_eq!(app.windows.keys(), [a], "the window closed");
    assert!(
        !app.host.graph().has_window(WindowId(b.0)),
        "and the graph's"
    );
    assert!(app.host.graph().chart(chart).is_none(), "with its chart");
    app.redo();
    assert_eq!(app.windows.keys(), [a, b], "it opens again");
    assert_eq!(app.charts(b), [chart], "with its chart");
}

#[test]
fn the_focused_window_follows_the_keyboard() {
    let mut app = App::new("windows-focus", false);
    let a = app.open(None);
    let b = app.open(None);
    let windows = &mut app.windows;
    let host = &mut app.host;
    assert_eq!(windows.focused(), None, "at first");
    windows.set_focused(host, a, true);
    assert_eq!(windows.focused(), Some(a), "a got it");
    windows.set_focused(host, b, false);
    assert_eq!(
        windows.focused(),
        Some(a),
        "b losing it doesn't take it from a"
    );
    windows.set_focused(host, b, true);
    assert_eq!(windows.focused(), Some(b), "b got it");
    windows.set_focused(host, b, false);
    assert_eq!(windows.focused(), None, "b lost it");
    windows.set_focused(host, WindowKey(9), true);
    assert_eq!(windows.focused(), None, "a window that isn't open");
    windows.set_focused(host, a, true);
    windows.close(host, a);
    assert_eq!(app.windows.focused(), None, "a closed");
}

#[test]
fn a_chart_moves_between_windows_with_its_id_link_and_view() {
    let mut app = App::new("windows-move", true);
    let a = app.open(Some(1));
    let b = app.open(Some(2));
    let c = app.open(Some(3));
    // A zoomed view, to see that it moves along.
    app.input(c, &wheel(1.0, 124.0), ONE);
    let moving = app.first(c);
    let zoomed = app.range(c, moving);
    assert_ne!(zoomed, ChartRange::All, "the wheel zoomed c");

    let to = right_of(app.first(a));
    let closed = app.move_chart(moving, a, to).unwrap();
    assert_eq!(closed, Some(c), "c had one chart, so it closed");
    assert_eq!(app.windows.keys(), vec![a, b]);
    assert!(
        !app.host.graph().has_window(WindowId(c.0)),
        "so did the graph's"
    );
    assert_eq!(
        app.charts(a)[1],
        moving,
        "the chart keeps its id, right of a's"
    );
    assert_eq!(
        app.host.graph().chart(moving).unwrap().window,
        WindowId(a.0),
        "the graph's chart moved"
    );
    let state = app.windows.window(a).unwrap().layout().unwrap();
    let state = state.chart(moving).unwrap();
    assert_eq!(state.link, Some(LinkGroup(3)), "its link moved with it");
    assert_eq!(state.range, zoomed, "its range moved with it");

    let to = right_of(app.first(b));
    let closed = app.move_chart(moving, b, to).unwrap();
    assert_eq!(closed, None, "a keeps a chart, so it stays open");
    assert_eq!(app.charts(a).len(), 1, "a has one again");
    assert!(
        app.windows.window(a).unwrap().view(moving).is_none(),
        "its view left a"
    );
    assert_eq!(app.charts(b).len(), 2, "b has two");
    assert!(
        app.windows.window(b).unwrap().view(moving).is_some(),
        "with a view"
    );
}

#[test]
fn undoing_a_move_puts_the_chart_and_its_window_back() {
    let mut app = App::new("windows-undo-move", true);
    let a = app.open(None);
    let c = app.open(None);
    let moving = app.first(c);
    app.input(c, &wheel(1.0, 124.0), ONE);
    let to = right_of(app.first(a));
    app.move_chart(moving, a, to).unwrap();
    app.input(a, &wheel(1.0, 124.0), TWO);
    let kept = app.range(a, app.first(a));
    assert_ne!(kept, ChartRange::All, "a's own chart zoomed after the move");

    app.undo();
    assert_eq!(app.windows.keys(), [a, c], "c opens again");
    assert_eq!(app.charts(c), [moving], "with the chart");
    assert_eq!(app.charts(a).len(), 1, "a has its own chart alone");
    assert_eq!(
        app.range(a, app.first(a)),
        kept,
        "a chart that stays keeps its range"
    );
    assert!(
        app.windows.window(c).unwrap().view(moving).is_some(),
        "the chart keeps its view"
    );
    assert_eq!(
        app.host.graph().chart(moving).unwrap().window,
        WindowId(c.0)
    );
    assert!(!app.draw(c, ONE).is_empty(), "the window draws its chart");

    app.redo();
    assert_eq!(app.windows.keys(), [a], "c closes again");
    assert_eq!(app.charts(a), [app.first(a), moving]);
}

#[test]
fn a_refused_move_leaves_the_windows_and_the_graph_as_they_were() {
    let mut app = App::new("windows-refused-move", false);
    let a = app.open(None);
    let b = app.open(None);
    let (in_a, in_b) = (app.first(a), app.first(b));
    let missing = WindowKey(7);
    let saved = app.host.graph().save();
    let cases = [
        ("the same window", in_a, a, in_a, WindowError::SameWindow(a)),
        (
            "to no window",
            in_a,
            missing,
            in_b,
            WindowError::NoSuchWindow(missing),
        ),
        (
            "no such chart",
            ChartId(5),
            b,
            in_b,
            WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(5))),
        ),
        (
            "beside no such chart",
            in_a,
            b,
            ChartId(6),
            WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(6))),
        ),
    ];
    for (case, chart, to, next_to, expected) in cases {
        let error = app.move_chart(chart, to, right_of(next_to)).unwrap_err();
        assert_eq!(error, expected, "{case}");
        assert_eq!(app.windows.keys(), vec![a, b], "{case}: both still open");
        assert_eq!(app.charts(a), vec![in_a], "{case}: a as it was");
        assert_eq!(app.charts(b), vec![in_b], "{case}: b as it was");
        assert_eq!(
            app.host.graph().save(),
            saved,
            "{case}: the graph as it was"
        );
    }
}

#[test]
fn a_move_the_host_refuses_changes_nothing() {
    let mut app = App::new("windows-host-refuses", false);
    let a = app.open(None);
    let b = app.open(None);
    let moving = app.first(b);
    // The graph lost the window, as a hand-made edit could do.
    app.host.graph_mut().remove_window(WindowId(a.0));
    let saved = app.host.graph().save();
    let to = right_of(app.first(a));
    assert_eq!(
        app.move_chart(moving, a, to),
        Err(WindowError::Edit(StackError::Chart(
            ChartError::NoSuchWindow(WindowId(a.0))
        ))),
    );
    assert_eq!(app.charts(b), [moving], "the chart stayed");
    assert_eq!(app.host.graph().save(), saved, "the graph as it was");
}

#[test]
fn a_refused_move_out_of_a_window_of_two_keeps_both_charts() {
    let mut app = App::new("windows-refused-two", false);
    let left = app.two_charts(None);
    let other = app.open(None);
    let before = app.charts(left);
    let error = app
        .move_chart(before[1], other, right_of(ChartId(99)))
        .unwrap_err();
    assert_eq!(
        error,
        WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(99)))
    );
    assert_eq!(app.charts(left), before, "the chart stayed");
    assert!(
        app.windows.window(left).unwrap().view(before[1]).is_some(),
        "with its view"
    );
}

#[test]
fn a_split_adds_a_chart_beside_another_in_one_undo_step() {
    let mut app = App::new("windows-split", false);
    let key = app.open(Some(1));
    let left = app.first(key);
    let new = NewChart {
        symbol: "ETH".into(),
        ..new_chart(Some(2))
    };
    let added = app
        .windows
        .split(&mut app.host, key, right_of(left), new)
        .unwrap();
    assert_eq!(app.charts(key), [left, added]);
    let state = app.host.graph().chart(added).unwrap();
    assert_eq!(
        (state.window, state.symbol.as_str()),
        (WindowId(key.0), "ETH")
    );
    assert_eq!(app.windows.shown_charts(key), [left, added]);
    let saved = app.host.graph().save();
    let refused = app
        .windows
        .split(&mut app.host, key, right_of(ChartId(99)), new_chart(None));
    assert_eq!(
        refused,
        Err(WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(
            99
        )))),
        "beside no such chart"
    );
    assert_eq!(app.host.graph().save(), saved, "the graph as it was");
    assert_eq!(
        app.windows
            .split(&mut app.host, WindowKey(9), right_of(left), new_chart(None)),
        Err(WindowError::NoSuchWindow(WindowKey(9)))
    );

    app.undo();
    assert_eq!(app.charts(key), [left], "the split went");
    assert!(app.host.graph().chart(added).is_none(), "with the chart");
    app.redo();
    assert_eq!(app.charts(key), [left, added], "and came back");
}

#[test]
fn closing_a_chart_removes_it_and_its_series_in_one_undo_step() {
    let mut app = App::new("windows-close-chart", false);
    let key = app.two_charts(None);
    let [left, right] = app.charts(key)[..] else {
        panic!("two charts");
    };
    let owned = testing::line(app.rows, "half", right);
    let owned = app
        .host
        .graph_mut()
        .add_series(achart_core::Series {
            owner: Some(Owner::Chart(right)),
            ..owned
        })
        .unwrap();
    assert_eq!(
        app.windows.close_chart(&mut app.host, key, right),
        Ok(None),
        "the window keeps a chart"
    );
    assert_eq!(app.charts(key), [left]);
    assert!(
        app.host.graph().chart(right).is_none(),
        "the graph's chart went"
    );
    assert!(
        app.host.graph().series(owned).is_none(),
        "with the line it owned"
    );
    app.undo();
    assert_eq!(app.charts(key), [left, right], "an undo puts it back");
    assert!(app.host.graph().series(owned).is_some(), "and the line");

    assert_eq!(
        app.windows.close_chart(&mut app.host, key, ChartId(99)),
        Err(WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(
            99
        ))))
    );
    assert_eq!(
        app.windows.close_chart(&mut app.host, WindowKey(9), left),
        Err(WindowError::NoSuchWindow(WindowKey(9)))
    );
    app.windows.close_chart(&mut app.host, key, right).unwrap();
    assert_eq!(
        app.windows.close_chart(&mut app.host, key, left),
        Ok(Some(key)),
        "the last chart takes the window"
    );
    assert!(app.windows.keys().is_empty());
    assert!(!app.host.graph().has_window(WindowId(key.0)));
    app.undo();
    assert_eq!(app.windows.keys(), [key], "the window opens again");
    assert_eq!(app.charts(key), [left]);
}

#[test]
fn closing_a_window_is_one_undo_step() {
    let mut app = App::new("windows-undo-close", true);
    let key = app.two_charts(Some(1));
    let ids = app.charts(key);
    app.input(key, &wheel(1.0, 124.0), TWO);
    assert!(app.windows.close(&mut app.host, key));
    assert!(
        app.host.graph().charts().next().is_none(),
        "the graph's charts went"
    );
    app.undo();
    assert_eq!(app.windows.keys(), [key]);
    assert_eq!(app.charts(key), ids, "with its charts");
    assert_eq!(
        app.range(key, ids[0]),
        ChartRange::All,
        "a chart that comes back shows every row"
    );
    assert_eq!(divider_lines(&app.draw(key, TWO)), 1, "it draws both");
    app.redo();
    assert!(app.windows.keys().is_empty(), "a redo closes it again");
}

#[test]
fn walked_hands_the_app_its_own_edits() {
    let mut app = App::new("windows-app-edits", false);
    let key = app.open(None);
    let graph = app.host.graph_mut();
    graph.begin_group();
    graph.app_edit(AppEdit {
        apply: vec![1],
        take_back: vec![2],
    });
    graph.end_group();
    assert_eq!(app.undo(), [vec![2]], "the app's edit");
    assert_eq!(app.redo(), [vec![1]]);
    assert_eq!(app.windows.keys(), [key], "the windows as they were");
    let this = super::edit::encode(&[]);
    let later = b"24:achart-desktop.layouts.2,1:0,4:null,".to_vec();
    let walked = app.windows.walked(
        app.host.graph(),
        &[vec![3], this.clone(), later],
        |_, _, _| ChartView::new(),
    );
    assert_eq!(
        walked,
        [vec![3]],
        "the windows' own edits stay with them, a later version's skipped"
    );
    assert_eq!(app.windows.keys(), [key], "the later edit changed nothing");
    let later = this.clone();
    let broken = [later, b"2:{,".to_vec()].concat();
    assert!(
        app.windows
            .walked(app.host.graph(), &[broken], |_, _, _| ChartView::new())
            .is_empty(),
        "an edit of the windows that doesn't read is skipped"
    );
}

#[test]
fn a_chart_s_app_edit_holds_no_viewport() {
    let mut app = App::new("windows-no-viewports", true);
    let key = app.two_charts(None);
    app.input(key, &wheel(1.0, 124.0), TWO);
    let right = app.charts(key)[1];
    app.windows.close_chart(&mut app.host, key, right).unwrap();
    let saved = app.host.graph().save();
    let step = saved.history.undo.last().unwrap();
    let app_edit = step
        .edits
        .iter()
        .find_map(|edit| {
            if let achart_core::SavedEdit::App(edit) = edit {
                Some(edit.clone())
            } else {
                None
            }
        })
        .unwrap();
    let text = String::from_utf8(app_edit.take_back).unwrap();
    assert!(text.contains("\"viewport\": null"), "{text}");
    assert!(!text.contains("\"start\""), "no range: {text}");
}

#[test]
fn a_moved_chart_leaves_its_pointer_and_focus_behind() {
    let mut app = App::new("windows-move-pointer", true);
    let left = app.two_charts(Some(1));
    let other = app.open(None);
    let ids = app.charts(left);
    app.input(left, &pointer(PointerAction::Moved, 320.0, 60.0), TWO);
    let press = pointer(PointerAction::Pressed(Button::Primary), 320.0, 60.0);
    app.input(left, &press, TWO);
    assert_eq!(
        app.windows.window(left).unwrap().focus(),
        Some(ids[1]),
        "the right chart has the keys"
    );
    let to = right_of(app.first(other));
    app.move_chart(ids[1], other, to).unwrap();
    assert_eq!(
        app.windows.window(left).unwrap().focus(),
        Some(ids[0]),
        "the chart left keeps them"
    );
    let commands = app.draw(other, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        0,
        "the pointer was over the other window"
    );
    assert!(app.windows.window(other).unwrap().view(ids[1]).is_some());
}

#[test]
fn each_chart_and_window_keeps_its_own_viewport() {
    let mut app = App::new("windows-viewports", true);
    let left = app.two_charts(None);
    let other = app.open(None);
    let ids = app.charts(left);
    assert!(
        app.input(left, &wheel(1.0, 372.0), TWO),
        "the wheel over the right chart"
    );
    assert_eq!(
        app.range(left, ids[0]),
        ChartRange::All,
        "the left chart didn't move"
    );
    assert_ne!(
        app.range(left, ids[1]),
        ChartRange::All,
        "the right one zoomed"
    );
    let in_other = app.first(other);
    assert_eq!(
        app.range(other, in_other),
        ChartRange::All,
        "nor did the other window"
    );
}

#[test]
fn keys_go_to_the_chart_last_clicked_in_each_window() {
    let mut app = App::new("windows-keys-focus", true);
    let left = app.two_charts(None);
    let other = app.open(None);
    let ids = app.charts(left);
    let home = key(Key::Named(NamedKey::Home), KeyState::Pressed);
    assert_eq!(
        app.windows.window(left).unwrap().focus(),
        Some(ids[0]),
        "the first chart at first"
    );
    for x in [124.0, 372.0] {
        // Zoom both charts.
        app.input(left, &wheel(1.0, x), TWO);
    }
    let press = pointer(PointerAction::Pressed(Button::Primary), 372.0, 60.0);
    app.input(left, &press, TWO);
    assert_eq!(
        app.windows.window(left).unwrap().focus(),
        Some(ids[1]),
        "the click focused the right chart"
    );
    assert_eq!(
        app.windows.window(other).unwrap().focus(),
        Some(app.first(other)),
        "not the other window's"
    );
    assert!(app.input(left, &home, TWO), "Home");
    assert_eq!(
        app.range(left, ids[1]),
        ChartRange::All,
        "Home reset the focused chart"
    );
    assert_ne!(
        app.range(left, ids[0]),
        ChartRange::All,
        "and left the other"
    );
}

#[test]
fn touches_go_to_the_chart_a_finger_is_on() {
    let mut app = App::new("windows-touches", true);
    let left = app.two_charts(None);
    let ids = app.charts(left);
    // Pixel 372 is the middle of the right chart, at 45 ns, and 200 pixels are 90 ns.
    let send = |app: &mut App, phase, finger, x| app.input(left, &touch(phase, finger, x), TWO);
    assert!(
        !send(&mut app, TouchPhase::Moved, 1, 372.0),
        "a move without a touch goes nowhere"
    );
    assert!(
        send(&mut app, TouchPhase::Started, 1, 372.0),
        "a touch, which makes the right chart the active one"
    );
    assert!(send(&mut app, TouchPhase::Moved, 1, 392.0), "a pan");
    // The second finger lands on the left chart, and the pinch stays on the right one.
    assert!(
        !send(&mut app, TouchPhase::Started, 2, 232.0),
        "a second finger"
    );
    assert!(send(&mut app, TouchPhase::Moved, 2, 272.0), "a pinch");
    assert!(!send(&mut app, TouchPhase::Ended, 1, 392.0), "a lift");
    assert!(!send(&mut app, TouchPhase::Ended, 2, 272.0), "a lift");
    assert!(
        !send(&mut app, TouchPhase::Moved, 2, 100.0),
        "a move after the fingers lifted"
    );
    assert_eq!(
        app.range(left, ids[0]),
        ChartRange::All,
        "the left chart didn't move"
    );
    let zoomed = app.range(left, ids[1]);
    assert!(
        app.width_of(left, ids[1], zoomed) > app.width_of(left, ids[1], ChartRange::All),
        "the right chart zoomed out: {zoomed:?}"
    );
    assert_eq!(
        app.windows.window(left).unwrap().focus(),
        Some(ids[1]),
        "the touch focused the right chart"
    );
}

#[test]
fn linked_charts_in_a_window_follow_the_crosshair() {
    let mut app = App::new("windows-linked", true);
    let left = app.two_charts(Some(1));
    app.input(left, &pointer(PointerAction::Moved, 70.0, 60.0), TWO);
    let commands = app.draw(left, TWO);
    // The left chart's two lines, and the right chart's vertical one.
    assert_eq!(crosshair_lines(&commands), 3, "{commands:?}");

    app.input(left, &pointer(PointerAction::Moved, 320.0, 60.0), TWO);
    let commands = app.draw(left, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        3,
        "over the right chart: {commands:?}"
    );

    app.input(left, &pointer(PointerAction::Left, 0.0, 0.0), TWO);
    let commands = app.draw(left, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        0,
        "the pointer left: {commands:?}"
    );
}

#[test]
fn the_pointer_moving_over_and_off_a_chart_redraws() {
    let mut app = App::new("windows-pointer-off", true);
    let left = app.two_charts(None);
    let over = pointer(PointerAction::Moved, 70.0, 60.0);
    assert!(app.input(left, &over, TWO), "over the left chart");
    // Off the window while a button is held, which keeps the pointer's events coming.
    let off = pointer(PointerAction::Moved, 600.0, 60.0);
    assert!(app.input(left, &off, TWO), "off every chart");
    let commands = app.draw(left, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        0,
        "no crosshair left: {commands:?}"
    );
}

#[test]
fn a_press_that_stops_a_followed_crosshair_redraws() {
    let mut app = App::new("windows-press-stops", true);
    let a = app.two_charts(Some(1));
    let c = app.open(Some(1));
    app.input(c, &pointer(PointerAction::Moved, 70.0, 60.0), ONE);
    assert!(app.receive().0, "both charts of a follow c");
    // The press over a's left chart, where the pointer hadn't moved, gives it no crosshair,
    // and its linked chart stops following c's.
    let press = pointer(PointerAction::Pressed(Button::Primary), 70.0, 60.0);
    assert!(app.input(a, &press, TWO), "the right chart changed");
    let commands = app.draw(a, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        1,
        "the left chart still follows c: {commands:?}"
    );
}

#[test]
fn charts_in_no_group_follow_nothing() {
    let mut app = App::new("windows-no-group", true);
    let left = app.two_charts(None);
    app.input(left, &pointer(PointerAction::Moved, 70.0, 60.0), TWO);
    let commands = app.draw(left, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        2,
        "the left chart's alone: {commands:?}"
    );
}

#[test]
fn linked_charts_in_other_windows_follow_through_the_bus() {
    let mut app = App::new("windows-bus", true);
    let a = app.open(Some(1));
    let b = app.open(Some(1));
    let c = app.open(Some(2));
    app.input(a, &pointer(PointerAction::Moved, 70.0, 60.0), ONE);
    assert_eq!(
        app.windows.receive(&mut app.host, &mut |_, _| {}),
        (false, Vec::new()),
        "nothing delivered yet"
    );
    assert_eq!(app.receive(), (true, Vec::new()), "b follows");
    let lines = |app: &mut App, key| crosshair_lines(&app.draw(key, ONE));
    assert_eq!(lines(&mut app, b), 1, "b in a's group");
    assert_eq!(lines(&mut app, c), 0, "c in another group");

    app.input(a, &pointer(PointerAction::Left, 0.0, 0.0), ONE);
    assert!(app.receive().0, "b stops following");
    assert_eq!(lines(&mut app, b), 0, "the pointer left a");
}

/// Where the window `key` draws its first vertical crosshair line, if it draws one.
fn crosshair_x(app: &mut App, key: WindowKey) -> Option<f32> {
    let commands = app.draw(key, ONE);
    commands.iter().find_map(|command| {
        if let Command::Segments { stroke, segments } = command
            && stroke.color == Paint::Token(ColorToken::Crosshair)
        {
            segments.first().map(|[top, _]| top.x)
        } else {
            None
        }
    })
}

#[test]
fn home_under_a_resting_pointer_moves_the_linked_crosshairs() {
    let mut app = App::new("windows-home", true);
    let a = app.open(Some(1));
    let b = app.open(Some(1));
    let send = |app: &mut App, input| {
        app.input(a, &input, ONE);
        app.receive()
    };
    // Zoom in on the last rows, then rest the pointer near the left edge.
    send(&mut app, pointer(PointerAction::Moved, 200.0, 60.0));
    send(&mut app, wheel(3.0, 200.0));
    send(&mut app, pointer(PointerAction::Moved, 60.0, 60.0));
    let zoomed = crosshair_x(&mut app, b);
    assert!(zoomed.is_some(), "b follows a");
    let home = key(Key::Named(NamedKey::Home), KeyState::Pressed);
    assert!(send(&mut app, home).0, "b follows a's new row");
    let shown_all = crosshair_x(&mut app, b);
    assert!(
        shown_all.is_some() && shown_all != zoomed,
        "Home put a's crosshair on an earlier row: {zoomed:?} then {shown_all:?}"
    );
}

#[test]
fn a_chart_moved_from_under_the_pointer_takes_its_crosshair_away() {
    let mut app = App::new("windows-moved-crosshair", true);
    let left = app.two_charts(Some(1));
    let watching = app.open(Some(1));
    let target = app.open(Some(1));
    let ids = app.charts(left);
    app.input(left, &pointer(PointerAction::Moved, 320.0, 60.0), TWO);
    app.receive();
    assert!(crosshair_x(&mut app, watching).is_some(), "at first");

    let to = right_of(app.first(target));
    app.move_chart(ids[1], target, to).unwrap();
    let commands = app.draw(left, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        0,
        "the chart left behind stops following: {commands:?}"
    );
    assert!(app.receive().0, "the other windows stop following");
    assert_eq!(crosshair_x(&mut app, watching), None, "nor in another");

    // The pointer moves on over the chart left behind, which gets no `Left` for the moved one.
    app.input(left, &pointer(PointerAction::Moved, 70.0, 60.0), TWO);
    let commands = app.draw(left, TWO);
    assert_eq!(crosshair_lines(&commands), 2, "its own: {commands:?}");
}

#[test]
fn moving_or_closing_the_last_chart_under_the_pointer_takes_its_crosshair_away() {
    let mut app = App::new("windows-last-crosshair", true);
    let watching = app.open(Some(1));
    let over = pointer(PointerAction::Moved, 70.0, 60.0);
    for closes in [true, false] {
        let a = app.open(Some(1));
        app.input(a, &over, ONE);
        app.receive();
        assert!(crosshair_x(&mut app, watching).is_some(), "{closes}");
        if closes {
            app.windows.close(&mut app.host, a);
        } else {
            let to = right_of(app.first(watching));
            let chart = app.first(a);
            app.move_chart(chart, watching, to).unwrap();
        }
        app.receive();
        // The moved chart sits beside `watching`'s own, which would still follow it.
        let size = if closes { ONE } else { TWO };
        let lines = crosshair_lines(&app.draw(watching, size));
        assert_eq!(lines, 0, "closes: {closes}");
    }
}

#[test]
fn a_window_skips_the_crosshairs_it_published() {
    let mut app = App::new("windows-own-crosshair", true);
    let a = app.open(Some(1));
    app.input(a, &pointer(PointerAction::Moved, 70.0, 60.0), ONE);
    assert_eq!(app.receive(), (false, Vec::new()), "a's own");
}

#[test]
fn crosshairs_from_plugins_reach_every_window_and_garbage_is_skipped() {
    let mut app = App::new("windows-plugin-crosshair", true);
    let a = app.open(Some(1));
    let b = app.open(None);
    let message = |group: Option<u64>| Crosshair {
        source: "example.panel".into(),
        group,
        at: Some(CrosshairAt {
            time: Timestamp(30),
            price: Some(1.0),
        }),
    };
    app.bus.publish(Crosshair::TOPIC, vec![0xc1]).unwrap();
    app.bus
        .publish(Crosshair::TOPIC, message(None).encode().unwrap())
        .unwrap();
    assert_eq!(app.receive(), (false, Vec::new()), "garbage, and no group");
    app.bus
        .publish(Crosshair::TOPIC, message(Some(1)).encode().unwrap())
        .unwrap();
    assert!(app.receive().0, "group 1");
    assert_eq!(
        crosshair_lines(&app.draw(a, ONE)),
        1,
        "a's chart is in group 1"
    );
    assert_eq!(crosshair_lines(&app.draw(b, ONE)), 0, "b's is in none");
}

#[test]
fn a_symbol_follows_its_group_across_windows_in_one_undo_step() {
    let mut app = App::new("windows-symbol", false);
    let a = app.open(Some(1));
    let b = app.open(Some(1));
    let c = app.open(None);
    let (in_a, in_b, in_c) = (app.first(a), app.first(b), app.first(c));
    let changed = app
        .windows
        .set_symbol(&mut app.host, a, in_a, "BTCUSDT")
        .unwrap();
    assert_eq!(
        changed,
        [
            SymbolChanged {
                window: a,
                chart: in_a,
                old: String::new(),
            },
            SymbolChanged {
                window: b,
                chart: in_b,
                old: String::new(),
            },
        ],
        "a's chart and b's, which is in its group"
    );
    assert_eq!(app.symbol(in_b), "BTCUSDT", "the graph's chart");
    assert_eq!(app.symbol(in_c), "", "c is in no group");
    assert_eq!(
        app.receive(),
        (false, Vec::new()),
        "the windows skip their own change"
    );
    app.undo();
    assert_eq!(
        [app.symbol(in_a), app.symbol(in_b)],
        [String::new(), String::new()],
        "one undo takes back both"
    );
    app.redo();
    let again = app
        .windows
        .set_symbol(&mut app.host, b, in_b, "BTCUSDT")
        .unwrap();
    assert!(again.is_empty(), "nothing changed");

    let changed = app
        .windows
        .set_symbol(&mut app.host, c, in_c, "ETHUSDT")
        .unwrap();
    assert_eq!(changed.len(), 1, "c's own chart");
    deliver_all(&app.bus);
    assert!(
        app.bus.listen(SymbolChange::TOPIC).take().is_empty(),
        "c is in no group, so nothing went out"
    );
}

#[test]
fn a_symbol_needs_its_window_and_chart() {
    let mut app = App::new("windows-symbol-refused", false);
    let a = app.open(Some(1));
    let in_a = app.first(a);
    let missing = WindowKey(9);
    assert_eq!(
        app.windows.set_symbol(&mut app.host, missing, in_a, "X"),
        Err(WindowError::NoSuchWindow(missing))
    );
    assert_eq!(
        app.windows.set_symbol(&mut app.host, a, ChartId(80), "X"),
        Err(WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(
            80
        ))))
    );
}

#[test]
fn a_symbol_goes_out_for_plugins() {
    let mut app = App::new("windows-symbol-out", false);
    let a = app.open(Some(1));
    let listener = app.bus.listen(SymbolChange::TOPIC);
    let in_a = app.first(a);
    app.windows
        .set_symbol(&mut app.host, a, in_a, "SOL")
        .unwrap();
    deliver_all(&app.bus);
    let sent: Vec<SymbolChange> = listener
        .take()
        .iter()
        .map(|delivered| SymbolChange::decode(&delivered.message).unwrap())
        .collect();
    assert_eq!(
        sent,
        [SymbolChange {
            source: format!("window:{}", a.0),
            group: Some(1),
            symbol: "SOL".into(),
        }]
    );
}

#[test]
fn a_symbol_from_a_plugin_sets_the_group_and_garbage_is_skipped() {
    let mut app = App::new("windows-plugin-symbol", false);
    let a = app.open(Some(4));
    let b = app.open(Some(4));
    app.bus.publish(SymbolChange::TOPIC, vec![0xc1]).unwrap();
    let change = |group: Option<u64>| SymbolChange {
        source: "example.watchlist".into(),
        group,
        symbol: "SOL".into(),
    };
    for group in [None, Some(5)] {
        app.bus
            .publish(SymbolChange::TOPIC, change(group).encode().unwrap())
            .unwrap();
    }
    assert_eq!(app.receive(), (false, Vec::new()), "nothing for group 4");
    app.bus
        .publish(SymbolChange::TOPIC, change(Some(4)).encode().unwrap())
        .unwrap();
    let (in_a, in_b) = (app.first(a), app.first(b));
    let changed = |window, chart| SymbolChanged {
        window,
        chart,
        old: String::new(),
    };
    assert_eq!(
        app.receive(),
        (true, vec![changed(a, in_a), changed(b, in_b)])
    );
    assert_eq!(app.symbol(in_b), "SOL");
    app.undo();
    assert_eq!(
        [app.symbol(in_a), app.symbol(in_b)],
        [String::new(), String::new()],
        "one undo step"
    );
}

/// Publishes `symbol` for the link group `group` as a plugin would.
fn publish_symbol(bus: &Bus, group: Option<u64>, symbol: &str) {
    let change = SymbolChange {
        source: "example.watchlist".into(),
        group,
        symbol: symbol.into(),
    };
    bus.publish(SymbolChange::TOPIC, change.encode().unwrap())
        .unwrap();
}

#[test]
fn deferred_symbols_leave_crosshairs_live_and_can_be_dropped() {
    let mut app = App::new("windows-deferred-drop", true);
    let a = app.open(Some(4));
    let chart = app.first(a);
    app.windows
        .set_symbol(&mut app.host, a, chart, "BTC")
        .unwrap();
    // Make the window's echo differ from the current label.
    app.undo();
    app.bus.publish(SymbolChange::TOPIC, vec![0xc1]).unwrap();
    publish_symbol(&app.bus, None, "SOL");
    publish_symbol(&app.bus, Some(5), "SOL");
    publish_symbol(&app.bus, Some(4), "");
    publish_symbol(&app.bus, Some(4), "ETH");
    publish_symbol(&app.bus, Some(4), "SOL");
    deliver_all(&app.bus);
    let (redraw, requests) = app.windows.receive_deferred();
    assert!(!redraw);
    assert_eq!(
        requests
            .iter()
            .map(super::SymbolRequest::symbol)
            .collect::<Vec<_>>(),
        ["", "ETH", "SOL"]
    );
    let crosshair = Crosshair {
        source: "example.panel".into(),
        group: Some(4),
        at: Some(CrosshairAt {
            time: Timestamp(30),
            price: None,
        }),
    };
    app.bus
        .publish(Crosshair::TOPIC, crosshair.encode().unwrap())
        .unwrap();
    deliver_all(&app.bus);
    let (redraw, more) = app.windows.receive_deferred();
    assert!(redraw);
    assert!(more.is_empty());
    assert_eq!(crosshair_lines(&app.draw(a, ONE)), 1);
    drop(requests);
    assert_eq!(app.receive(), (false, vec![]));
    assert_eq!(app.symbol(chart), "");
    app.redo();
    assert_eq!(app.symbol(chart), "BTC");
}

#[test]
fn deferred_symbols_keep_a_return_to_the_current_label_in_bus_order() {
    let mut app = App::new("windows-deferred-order", false);
    let a = app.open(Some(4));
    let chart = app.first(a);
    app.host.set_chart_symbol(chart, "X".into()).unwrap();
    publish_symbol(&app.bus, Some(4), "Y");
    publish_symbol(&app.bus, Some(4), "X");
    deliver_all(&app.bus);
    let requests = app.windows.receive_deferred().1;
    assert_eq!(requests.len(), 2);
    for (request, expected) in requests.into_iter().zip(["Y", "X"]) {
        assert_eq!(request.symbol(), expected);
        let changes = app
            .windows
            .accept_symbol(&mut app.host, request, |_, _| {})
            .unwrap()
            .unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(app.symbol(chart), expected);
    }
}

#[test]
fn deferred_symbol_in_a_later_delivery_supersedes_a_pending_lookup() {
    let mut app = App::new("windows-deferred-latest", false);
    let a = app.open(Some(4));
    let chart = app.first(a);
    app.host.set_chart_symbol(chart, "X".into()).unwrap();
    publish_symbol(&app.bus, Some(4), "Y");
    deliver_all(&app.bus);
    let pending = app.windows.receive_deferred().1.pop().unwrap();
    publish_symbol(&app.bus, Some(4), "X");
    deliver_all(&app.bus);
    let latest = app.windows.receive_deferred().1.pop().unwrap();
    assert_eq!(latest.group(), pending.group());
    assert_eq!(pending.symbol(), "Y");
    drop(pending);
    assert_eq!(latest.symbol(), "X");
    assert_eq!(
        app.windows
            .accept_symbol(&mut app.host, latest, |_, _| panic!("already shown")),
        Ok(None)
    );
    app.undo();
    assert_eq!(app.symbol(chart), "");
}

#[test]
fn deferred_symbol_refusal_rolls_back_labels_and_leaves_the_outer_group_open() {
    let mut app = App::new("windows-deferred-refused", false);
    let a = app.open(Some(4));
    let b = app.open(Some(4));
    let first = app.first(a);
    let second = app.first(b);
    let alert = crate::host::tests::wasm("achart-plugin-alert");
    let manifest = achart_host::read_manifest(&alert).unwrap();
    app.host.load_plugin(&alert, &manifest.permissions).unwrap();
    app.host
        .add_resolved(
            &manifest.id,
            Some(Owner::Chart(second)),
            YourDefaults::none(),
        )
        .unwrap();
    // The alert refuses an unmatched brace when the second chart switches to SOL.
    let target = crate::LayerTarget {
        plugin: manifest.id,
        scope: crate::TargetScope::Workspace,
        variant: crate::Variant::Symbol("SOL".into()),
    };
    app.host
        .set_settings_layer(&target, &achart_abi::Settings::new().with("text", "{"))
        .unwrap();
    publish_symbol(&app.bus, Some(4), "SOL");
    deliver_all(&app.bus);
    let request = app.windows.receive_deferred().1.pop().unwrap();
    let result = app
        .windows
        .accept_symbol(&mut app.host, request, |_, host| {
            host.graph_mut().begin_group();
            host.set_chart_timeframe(first, "1h".into()).unwrap();
        });
    assert!(matches!(
        result,
        Err(WindowError::Edit(StackError::Build { .. }))
    ));
    assert_eq!([app.symbol(first), app.symbol(second)], ["", ""]);
    assert_eq!(app.host.graph().chart(first).unwrap().timeframe, "1h");
    let walked = app
        .host
        .with_factory(|graph, factory| graph.abandon_group(factory))
        .unwrap();
    assert!(app.walked(walked).is_empty());
    assert_eq!(app.host.graph().chart(first).unwrap().timeframe, "");
}

#[test]
fn deferred_symbol_joins_the_apps_edits_after_the_preview() {
    let mut app = App::new("windows-deferred-accept", false);
    let a = app.open(Some(4));
    let b = app.open(Some(4));
    let charts = [app.first(a), app.first(b)];
    let [first, second] = charts;
    publish_symbol(&app.bus, Some(4), "SOL");
    deliver_all(&app.bus);
    let request = app.windows.receive_deferred().1.pop().unwrap();
    assert_eq!(request.group(), LinkGroup(4));
    assert_eq!(request.charts(), [(a, first), (b, second)]);
    app.host.set_chart_timeframe(first, "1h".into()).unwrap();
    let listener = app.bus.listen(SymbolChange::TOPIC);
    let changed = app
        .windows
        .accept_symbol(&mut app.host, request, |_, host| {
            assert_eq!(host.graph().chart(first).unwrap().symbol, "");
            host.graph_mut().begin_group();
        })
        .unwrap()
        .unwrap();
    assert_eq!(changed.iter().map(|c| c.chart).collect::<Vec<_>>(), charts);
    app.host.graph_mut().app_edit(AppEdit {
        apply: vec![1],
        take_back: vec![2],
    });
    app.host.graph_mut().end_group();
    deliver_all(&app.bus);
    assert!(listener.take().is_empty());
    assert_eq!(charts.map(|chart| app.symbol(chart)), ["SOL", "SOL"]);
    assert_eq!(app.undo(), [vec![2]]);
    assert_eq!(charts.map(|chart| app.symbol(chart)), ["", ""]);
    assert_eq!(app.host.graph().chart(first).unwrap().timeframe, "1h");
    assert_eq!(app.redo(), [vec![1]]);
    assert_eq!(charts.map(|chart| app.symbol(chart)), ["SOL", "SOL"]);
}

#[test]
fn deferred_symbol_already_shown_leaves_the_preview_alone() {
    let mut app = App::new("windows-deferred-shown", false);
    let a = app.open(Some(4));
    let chart = app.first(a);
    publish_symbol(&app.bus, Some(4), "SOL");
    deliver_all(&app.bus);
    let request = app.windows.receive_deferred().1.pop().unwrap();
    app.windows
        .set_symbol(&mut app.host, a, chart, "SOL")
        .unwrap();
    let changed = app
        .windows
        .accept_symbol(&mut app.host, request, |_, _| panic!("already shown"))
        .unwrap();
    assert_eq!(changed, None);
    app.undo();
    assert_eq!(app.symbol(chart), "");
}

#[test]
fn deferred_symbol_checks_membership_before_and_after_the_hook() {
    let mut app = App::new("windows-deferred-links", false);
    let a = app.open(Some(4));
    let first = app.first(a);
    publish_symbol(&app.bus, Some(4), "SOL");
    deliver_all(&app.bus);
    let request = app.windows.receive_deferred().1.pop().unwrap();
    let b = app.open(Some(4));
    let second = app.first(b);
    let changed = app
        .windows
        .accept_symbol(&mut app.host, request, |_, _| panic!("stale"))
        .unwrap();
    assert_eq!(changed, None);
    publish_symbol(&app.bus, Some(4), "SOL");
    deliver_all(&app.bus);
    let request = app.windows.receive_deferred().1.pop().unwrap();
    let changed = app
        .windows
        .accept_symbol(&mut app.host, request, |windows, host| {
            host.graph_mut().begin_group();
            windows.set_link_group(host, b, second, None).unwrap();
        })
        .unwrap();
    assert_eq!(changed, Some(vec![]));
    app.host.graph_mut().end_group();
    assert_eq!([app.symbol(first), app.symbol(second)], ["", ""]);
}

/// Delivers the bus and receives with a hook that records, at each call, the symbols of
/// `charts`. Returns what `receive` returned and those records.
fn receive_with_hook(
    app: &mut App,
    charts: [ChartId; 2],
) -> ((bool, Vec<SymbolChanged>), Vec<[String; 2]>) {
    deliver_all(&app.bus);
    let mut calls = Vec::new();
    let received = app.windows.receive(&mut app.host, &mut |_, host| {
        calls.push(charts.map(|chart| host.graph().chart(chart).unwrap().symbol.clone()));
    });
    (received, calls)
}

#[test]
fn before_edit_doesnt_run_when_no_symbol_changes_a_chart() {
    let mut app = App::new("windows-before-edit-none", false);
    let a = app.open(Some(4));
    let b = app.open(Some(5));
    let charts = [app.first(a), app.first(b)];
    // Bytes that don't decode.
    app.bus.publish(SymbolChange::TOPIC, vec![0xc1]).unwrap();
    publish_symbol(&app.bus, None, "SOL");
    publish_symbol(&app.bus, Some(6), "SOL"); // a group no chart is in
    publish_symbol(&app.bus, Some(4), ""); // the symbol a's chart shows
    let crosshair = Crosshair {
        source: "example.panel".into(),
        group: Some(4),
        at: None,
    };
    app.bus
        .publish(Crosshair::TOPIC, crosshair.encode().unwrap())
        .unwrap();
    let (_, calls) = receive_with_hook(&mut app, charts);
    assert!(calls.is_empty(), "{calls:?}");
}

#[test]
fn before_edit_runs_once_before_the_first_symbol_that_changes_a_chart() {
    let mut app = App::new("windows-before-edit-once", false);
    let a = app.open(Some(4));
    let b = app.open(Some(5));
    let charts = [app.first(a), app.first(b)];
    publish_symbol(&app.bus, Some(4), "SOL");
    publish_symbol(&app.bus, Some(5), "ETH");
    publish_symbol(&app.bus, Some(4), "BTC");
    let ((_, changed), calls) = receive_with_hook(&mut app, charts);
    let unset = [String::new(), String::new()];
    assert_eq!(calls, [unset], "once, before the first");
    assert_eq!(changed.len(), 3);
    assert_eq!(charts.map(|chart| app.symbol(chart)), ["BTC", "ETH"]);
}

#[test]
fn a_window_draws_its_charts_and_the_dividers_between_them() {
    let mut app = App::new("windows-draw", true);
    let left = app.two_charts(None);
    let single = app.open(None);
    let commands = app.draw(left, TWO);
    assert_eq!(divider_lines(&commands), 1, "one divider: {commands:?}");
    let legends = commands
        .iter()
        .filter(|command| {
            matches!(command, Command::Text { content, .. } if content.starts_with("close "))
        })
        .count();
    assert_eq!(legends, 2, "a legend for each chart");
    let commands = app.draw(single, ONE);
    assert_eq!(divider_lines(&commands), 0, "one chart: {commands:?}");
    assert!(app.draw(WindowKey(9), ONE).is_empty(), "no such window");
    assert!(
        !app.input(WindowKey(9), &wheel(1.0, 124.0), ONE),
        "input to no such window"
    );
}

#[test]
fn window_errors_explain_themselves() {
    let layout = WindowError::Layout(ChartLayoutError::LastChart);
    let edit = WindowError::Edit(StackError::Chart(ChartError::NoSuchChart(ChartId(4))));
    let cases = [
        (
            WindowError::NoSuchWindow(WindowKey(3)),
            "no window 3 is open",
            false,
        ),
        (
            WindowError::SameWindow(WindowKey(2)),
            "window 2 is where the chart is already",
            false,
        ),
        (layout, "a window needs at least one chart", true),
        (
            WindowError::Saved(WindowsError::DuplicateWindow(4)),
            "two windows have the key 4",
            true,
        ),
        (edit, "the graph has no chart 4", true),
    ];
    for (error, message, has_source) in cases {
        assert_eq!(error.to_string(), message);
        assert_eq!(error.source().is_some(), has_source, "{message}");
    }
    assert_eq!(
        WindowError::from(StackError::Chart(ChartError::IdsExhausted)),
        WindowError::Edit(StackError::Chart(ChartError::IdsExhausted))
    );
}

#[test]
fn the_windows_save_and_open_again_with_their_keys_and_charts() {
    let mut app = App::new("windows-save", true);
    let left = app.two_charts(Some(1));
    let other = app.open(None);
    let right = app.charts(left)[1];
    app.input(left, &wheel(1.0, 372.0), TWO);
    let saved = app.windows.saved();
    let keys: Vec<u64> = saved.iter().map(|window| window.key).collect();
    assert_eq!(keys, [left.0, other.0], "every window, by key");
    let zoomed = saved[0]
        .layout
        .as_ref()
        .unwrap()
        .chart(right)
        .unwrap()
        .range;
    assert_ne!(zoomed, ChartRange::All, "the zoomed chart's range");

    let mut restored = Windows::new(&Bus::new());
    let replaced = restored.open(&mut app.host, new_chart(None)).unwrap().0;
    restored.set_focused(&mut app.host, replaced, true);
    let mut asked = Vec::new();
    restored
        .restore(app.host.graph(), &saved, |key, id, state| {
            asked.push((key, id, state.link));
            ChartView::new()
        })
        .unwrap();
    assert_eq!(restored.saved(), saved, "the same windows");
    assert_eq!(restored.keys(), [left, other], "with their keys");
    assert_eq!(
        restored.focused(),
        None,
        "the window that had the keyboard closed"
    );
    let first_chart = app.charts(left)[0];
    let in_other = app.first(other);
    assert_eq!(
        asked,
        [
            (left, first_chart, Some(LinkGroup(1))),
            (left, right, Some(LinkGroup(1))),
            (other, in_other, None),
        ],
        "a view for each chart"
    );
    assert_eq!(
        draw(&mut restored, &mut app.host, left, TWO),
        app.draw(left, TWO),
        "the restored window draws the saved ranges"
    );
    let next = restored.open(&mut app.host, new_chart(None)).unwrap().0;
    assert!(
        next > replaced,
        "a new window's key is above the saved ones and the graph's: {next:?}"
    );
}

#[test]
fn a_windows_frame_saves_and_restores() {
    let mut app = App::new("windows-frame", false);
    let open = app.open(None);
    assert_eq!(
        app.windows.frame(open),
        WindowFrame::NONE,
        "nothing said yet"
    );
    let frame = WindowFrame {
        size: Some(FrameSize {
            width: 640,
            height: 480,
        }),
        position: Some(FramePosition { x: 20, y: -30 }),
        maximized: false,
        full_screen: true,
    };
    app.windows.set_frame(open, frame);
    assert_eq!(app.windows.frame(open), frame, "the frame it was given");
    let saved = app.windows.saved();
    assert_eq!(saved[0].frame, frame, "saved with the window");

    let closed = WindowKey(open.0 + 1);
    app.windows.set_frame(closed, frame);
    assert_eq!(
        app.windows.frame(closed),
        WindowFrame::NONE,
        "no such window"
    );

    app.windows.set_frame(open, WindowFrame::NONE);
    let graph = app.host.graph();
    app.windows
        .restore(graph, &saved, |_, _, _| ChartView::new())
        .unwrap();
    assert_eq!(app.windows.frame(open), frame, "restored with the window");
}

#[test]
fn a_refused_restore_leaves_the_windows_as_they_were() {
    let mut app = App::new("windows-refused-restore", false);
    let open = app.open(None);
    let layout = app.windows.window(open).unwrap().layout().cloned();
    let saved = |key| SavedWindow::new(key, layout.clone(), Vec::new());
    let graph = app.host.graph();
    let mut restore = |windows: &[SavedWindow]| {
        app.windows
            .restore(graph, windows, |_, _, _| ChartView::new())
    };
    assert_eq!(
        restore(&[saved(open.0), saved(open.0)]),
        Err(WindowError::Saved(WindowsError::DuplicateWindow(open.0))),
        "a key twice"
    );
    assert_eq!(
        restore(&[saved(open.0), saved(MAX_WINDOW_KEY)]),
        Err(WindowError::Saved(WindowsError::KeyTooHigh(MAX_WINDOW_KEY))),
        "a key at the bound"
    );
    let empty = SavedWindow {
        layout: None,
        ..saved(3)
    };
    assert_eq!(
        restore(&[empty]),
        Err(WindowError::Saved(WindowsError::EmptyWindow(3))),
        "a window that shows nothing"
    );
    assert_eq!(
        restore(&[saved(7)]),
        Err(WindowError::Saved(WindowsError::NoGraphWindow(7))),
        "a key that isn't the graph's window"
    );
    let chart = layout.as_ref().unwrap().charts()[0].0;
    assert_eq!(
        restore(&[SavedWindow {
            layout: Some(achart_view::ChartLayout::single(
                ChartId(50),
                chart_of(layout.as_ref())
            )),
            ..saved(open.0)
        }]),
        Err(WindowError::Saved(WindowsError::ChartNotInWindow {
            window: open.0,
            chart: ChartId(50),
        })),
        "a chart the graph doesn't have in the window"
    );
    assert_ne!(chart, ChartId(50));
    assert_eq!(app.windows.keys(), [open], "still the window that was open");
}

/// The state of the only chart of `layout`.
fn chart_of(layout: Option<&achart_view::ChartLayout>) -> Chart {
    layout.unwrap().charts()[0].1.clone()
}

#[test]
fn past_the_highest_key_open_takes_the_lowest_free_one() {
    let mut app = App::new("windows-highest", false);
    let top = WindowId(MAX_WINDOW_KEY - 1);
    let graph = app.host.graph_mut();
    assert!(graph.add_window(top));
    let chart = graph
        .add_chart(achart_core::ChartState {
            symbol: String::new(),
            timeframe: String::new(),
            window: top,
        })
        .unwrap();
    let saved = [SavedWindow::new(
        top.0,
        Some(achart_view::ChartLayout::single(chart, self::chart(None))),
        Vec::new(),
    )];
    app.windows
        .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
        .unwrap();
    assert_eq!(app.windows.keys(), [WindowKey(top.0)], "the highest key");
    let next = [app.open(None), app.open(None)];
    assert_eq!(
        next,
        [WindowKey(0), WindowKey(1)],
        "the lowest free keys, as none is left above"
    );
    app.windows.close(&mut app.host, WindowKey(0));
    assert_eq!(app.open(None), WindowKey(0), "a gap is filled");
    assert_eq!(app.open(None), WindowKey(2), "then the key after the last");
    assert_eq!(
        check_windows(&app.windows.saved()),
        Ok(()),
        "every key it gave saves"
    );
}

#[test]
fn the_pointer_doesnt_change_what_saves() {
    let mut app = App::new("windows-pointer-saves", true);
    let key = app.open(Some(1));
    let saved = app.windows.saved();
    app.input(key, &pointer(PointerAction::Moved, 124.0, 60.0), ONE);
    app.draw(key, ONE);
    assert_eq!(app.windows.saved(), saved, "the crosshair isn't saved");
    assert!(app.input(key, &wheel(1.0, 124.0), ONE), "the wheel zoomed");
    assert_ne!(app.windows.saved(), saved, "a zoom changes what saves");
}

/// Owns a new node by the graph's window `key`, as a panel of it.
fn panel_in(app: &mut App, key: WindowKey) -> NodeId {
    let panel = testing::rows(app.host.graph_mut(), vec![0]).unwrap();
    app.host
        .graph_mut()
        .set_owner(panel, Some(Owner::Window(WindowId(key.0))))
        .unwrap();
    panel
}

#[test]
fn a_restored_window_takes_its_panels_from_the_graph() {
    let mut app = App::new("windows-restored-panels", false);
    let open = app.open(None);
    let mut saved = app.windows.saved();
    assert_eq!(saved[0].panels, [], "a window the app opened has no panels");
    let panel = panel_in(&mut app, open);
    saved[0].panels = vec![NodeId::from_index(40)];
    app.windows
        .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
        .unwrap();
    assert_eq!(
        app.windows.window(open).unwrap().panels(),
        [panel],
        "the owners' panels"
    );
}

#[test]
fn a_graph_window_with_panels_and_no_layout_opens() {
    let mut app = App::new("windows-panel-only", false);
    let open = app.open(None);
    let saved = app.windows.saved();
    let lonely = WindowKey(7);
    assert!(app.host.graph_mut().add_window(WindowId(lonely.0)));
    let panel = panel_in(&mut app, lonely);
    assert!(
        app.host.graph_mut().add_window(WindowId(8)),
        "a window of nothing"
    );
    app.windows
        .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
        .unwrap();
    assert_eq!(
        app.windows.keys(),
        [open, lonely],
        "a window for the graph's window of a panel, none for the empty one"
    );
    let window = app.windows.window(lonely).unwrap();
    assert_eq!((window.layout(), window.panels()), (None, &[panel][..]));
    assert_eq!(app.open(None), WindowKey(9), "keys go on above it");

    app.host.graph_mut().set_owner(panel, None).unwrap();
    app.windows
        .walked(app.host.graph(), &[], |_, _, _| ChartView::new());
    assert_eq!(
        app.windows.keys(),
        [open, WindowKey(9)],
        "it closes once it owns no panel"
    );
    app.undo();
    assert!(
        app.windows.keys().contains(&lonely),
        "an undo that gives the window its panel back opens it"
    );
    app.redo();
    assert_eq!(
        app.windows.keys(),
        [open, WindowKey(9)],
        "a redo that takes it away closes it"
    );
}

#[test]
fn a_window_with_panels_stays_open_without_charts() {
    let mut app = App::new("windows-panels-stay", false);
    let a = app.open(None);
    let b = app.open(Some(2));
    let panel = panel_in(&mut app, b);
    let saved = app.windows.saved();
    app.windows
        .restore(app.host.graph(), &saved, |_, _, _| ChartView::new())
        .unwrap();

    let moved = app.first(b);
    let to = right_of(app.first(a));
    let closed = app.move_chart(moved, a, to).unwrap();
    assert_eq!(closed, None, "b holds a panel, so it stays open");
    assert_eq!(app.windows.keys(), [a, b]);
    let window = app.windows.window(b).unwrap();
    assert_eq!(window.layout(), None, "with no chart");
    assert_eq!(window.focus(), None, "nor a chart for keys");
    assert_eq!(window.panels(), [panel]);
    assert_eq!(app.draw(b, ONE), [], "it draws nothing");
    let home = key(Key::Named(NamedKey::Home), KeyState::Pressed);
    assert!(!app.input(b, &home, ONE), "keys go nowhere");
    let over = pointer(PointerAction::Moved, 124.0, 60.0);
    assert!(!app.input(b, &over, ONE), "nor the pointer");
    let saved = app.windows.saved();
    assert_eq!(
        (saved[1].key, &saved[1].layout),
        (b.0, &None),
        "it saves with no layout"
    );

    // Wherever `beside` says, a chart moved in is the window's only chart.
    let closed = app.move_chart(moved, b, right_of(ChartId(99))).unwrap();
    assert_eq!(closed, None, "a keeps its chart");
    let window = app.windows.window(b).unwrap();
    assert_eq!(app.charts(b), [moved], "b has the chart again");
    assert_eq!(window.focus(), Some(moved), "and it has the keys");
    let state = window.layout().unwrap().chart(moved).unwrap();
    assert_eq!(state.link, Some(LinkGroup(2)), "its link came along");
    assert_eq!(
        app.move_chart(ChartId(99), b, right_of(moved)),
        Err(WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(
            99
        )))),
        "a has no chart 99"
    );
}

mod inspect;
mod theme;

#[test]
fn a_linked_chart_s_symbol_resolves_its_nodes_in_the_switch_s_group() {
    use achart_abi::{Setting, Settings, SettingsCodec};

    use crate::host::tests::wasm;
    use crate::{LayerTarget, TargetScope, Variant};

    let mut app = App::new("windows-symbol-stack", false);
    app.host
        .load_plugin(&wasm("achart-plugin-sma"), &[])
        .unwrap();
    let a = app.open(Some(1));
    let b = app.open(Some(1));
    let (in_a, in_b) = (app.first(a), app.first(b));
    let node = app
        .host
        .add_resolved("achart.sma", Some(Owner::Chart(in_b)), YourDefaults::none())
        .unwrap();
    let eth = LayerTarget {
        plugin: "achart.sma".into(),
        scope: TargetScope::Workspace,
        variant: Variant::Symbol("ETHUSDT".into()),
    };
    let period = Settings::new().with("period", 7_i64);
    app.host.set_settings_layer(&eth, &period).unwrap();
    let period_of = |app: &App| {
        let description = app.host.graph().description(node).unwrap();
        let settings = Settings::decode(&description.settings).unwrap();
        settings.get("period").cloned().unwrap()
    };
    assert_eq!(period_of(&app), Setting::Int(20), "no variant applies yet");
    app.windows
        .set_symbol(&mut app.host, a, in_a, "ETHUSDT")
        .unwrap();
    assert_eq!(
        period_of(&app),
        Setting::Int(7),
        "the linked chart's node takes the symbol's variant"
    );
    app.undo();
    assert_eq!(
        period_of(&app),
        Setting::Int(20),
        "one undo takes back both"
    );
    assert_eq!(
        [app.symbol(in_a), app.symbol(in_b)],
        [String::new(), String::new()]
    );
}

#[test]
fn the_windows_follow_the_graph_without_their_app_edits() {
    let mut app = App::new("windows-drift", false);
    let key = app.open(None);
    let left = app.first(key);
    let added = app
        .windows
        .split(&mut app.host, key, right_of(left), new_chart(None))
        .unwrap();
    let mut layer = achart_draw::theme::Layer::new("c");
    layer.set(ColorToken::Up, achart_draw::Color::rgb(1, 2, 3));
    app.windows
        .set_chart_theme(&mut app.host, key, added, layer)
        .unwrap();
    // The layer's step, then the split's, whose app edits the app loses: the graph took the
    // chart and its layer back, the layout didn't.
    for _ in 0..2 {
        let _withheld = app.host.undo().unwrap();
    }
    app.windows
        .walked(app.host.graph(), &[], |_, _, _| ChartView::new());
    assert_eq!(
        app.windows.shown_charts(key),
        [left],
        "the chart the graph no longer has left the layout, with its view"
    );
    assert_eq!(
        app.windows.window(key).unwrap().chart_theme(added),
        None,
        "and its theme layer"
    );
    let mut workspace = achart_workspace::Workspace {
        graph: app.host.graph().save(),
        windows: app.windows.saved(),
        shells: BTreeMap::new(),
        stores: achart_workspace::StoresFolder::Plugins,
    };
    workspace.take_panels_from_owners();
    assert_eq!(
        achart_workspace::check_workspace(&workspace),
        Ok(()),
        "so the windows still save"
    );
}

#[test]
fn a_split_the_layout_refuses_takes_the_graph_s_chart_back() {
    let mut app = App::new("windows-split-refused", false);
    let key = app.open(None);
    let saved = app.host.graph().save();
    let refused = app
        .windows
        .split(&mut app.host, key, right_of(ChartId(99)), new_chart(None));
    assert!(refused.is_err());
    assert_eq!(app.host.graph().save(), saved, "the add was taken back");
    assert!(!app.host.graph().can_redo(), "no step to redo");
    app.windows.open(&mut app.host, new_chart(None)).unwrap();
    app.undo();
    assert_eq!(
        app.windows.keys(),
        [key],
        "the group was closed: the open is its own step"
    );
}

#[test]
fn walking_away_the_chart_under_the_pointer_takes_its_crosshair() {
    let mut app = App::new("windows-walk-hovered", true);
    let key = app.two_charts(Some(1));
    let right = app.charts(key)[1];
    app.windows.close_chart(&mut app.host, key, right).unwrap();
    app.undo();
    app.input(key, &pointer(PointerAction::Moved, 320.0, 60.0), TWO);
    assert_eq!(
        crosshair_lines(&app.draw(key, TWO)),
        3,
        "over the right chart"
    );
    app.redo();
    assert_eq!(app.charts(key).len(), 1, "the redo closed it again");
    // The pointer rested on the chart that went, so nothing is under it any more, even once an
    // undo brings the chart back.
    app.undo();
    assert_eq!(app.charts(key).len(), 2);
    let left = pointer(PointerAction::Left, 0.0, 0.0);
    assert!(
        !app.input(key, &left, TWO),
        "no chart had the pointer to lose"
    );
    assert_eq!(crosshair_lines(&app.draw(key, TWO)), 0, "no crosshair");
}

#[test]
fn free_key_takes_the_first_key_no_window_has() {
    let mut app = App::new("windows-free-key", false);
    for window in 0..4 {
        assert!(app.host.graph_mut().add_window(WindowId(window)));
    }
    let graph = app.host.graph();
    assert_eq!(
        app.windows.free_key(graph),
        WindowKey(4),
        "past keys 0 to 3"
    );
    assert_eq!(app.windows.free_key(graph), WindowKey(5), "counting on");
    app.windows.next_key = 2;
    assert_eq!(
        app.windows.free_key(graph),
        WindowKey(4),
        "skipping taken ones"
    );
    app.windows.next_key = MAX_WINDOW_KEY - 1;
    assert_eq!(
        app.windows.free_key(graph),
        WindowKey(MAX_WINDOW_KEY - 1),
        "the last key below the bound"
    );
    assert_eq!(
        app.windows.free_key(graph),
        WindowKey(4),
        "then the lowest key no window has"
    );
    assert_eq!(app.windows.next_key, MAX_WINDOW_KEY);
}

#[test]
fn closing_another_chart_leaves_the_pointer_where_it_is() {
    let mut app = App::new("windows-keep-hovered", true);
    let key = app.two_charts(Some(1));
    let right = app.charts(key)[1];
    app.input(key, &pointer(PointerAction::Moved, 70.0, 60.0), TWO);
    app.windows.close_chart(&mut app.host, key, right).unwrap();
    let left = pointer(PointerAction::Left, 0.0, 0.0);
    assert!(
        app.input(key, &left, ONE),
        "the chart under the pointer still had it, so leaving changes it"
    );
}
