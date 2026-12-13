use std::collections::BTreeMap;
use std::error::Error as _;

use achart_abi::bus::{Crosshair, CrosshairAt, SymbolChange, TopicMessage};
use achart_chart::testing::{self, Kinds, key, pointer, range, touch, wheel};
use achart_chart::{ChartView, SeriesInstances};
use achart_core::{Graph, NodeId, Timestamp};
use achart_draw::input::{Button, Key, KeyState, NamedKey, PointerAction, TouchPhase};
use achart_draw::theme::ColorToken;
use achart_draw::{Command, Paint};
use achart_host::Bus;
use achart_view::{Chart, ChartId, ChartLayoutError, Direction, LinkGroup, PaneLayout, Place};
use winit::dpi::PhysicalSize;

use super::{Beside, SymbolChanged, WindowError, WindowKey, Windows};
use crate::tests::deliver_all;
use crate::{MAX_WINDOW_KEY, SavedTheme, SavedWindow, WindowsError, check_windows};

/// A window of two charts side by side, each 248 pixels wide, as the chart tests' window is.
const TWO: PhysicalSize<u32> = PhysicalSize::new(496, 148);
/// A window of one chart.
const ONE: PhysicalSize<u32> = PhysicalSize::new(248, 148);

/// A chart in `link`, for the layout.
fn chart(link: Option<u64>) -> Chart {
    Chart {
        viewport: None,
        panes: PaneLayout::default(),
        link: link.map(LinkGroup),
        symbol: None,
    }
}

/// A view of the graph's chart `chart`.
fn view(chart: ChartId) -> ChartView {
    ChartView::new(chart)
}

/// A graph of `count` rows and a chart in it with a line of their `close`, which [`view`]
/// shows, stepped once if `stepped`.
fn graph(count: i32, stepped: bool) -> Result<(Graph, ChartId), String> {
    let (mut graph, rows) = testing::graph(count, stepped)?;
    let (chart, _) = testing::chart(&mut graph, rows, &["close"])?;
    Ok((graph, chart))
}

/// The draw list for the window `key` of `size`, with the series of the charts it shows
/// ready, as an app draws it.
pub(super) fn draw(
    windows: &mut Windows,
    graph: &mut Graph,
    key: WindowKey,
    size: PhysicalSize<u32>,
) -> Vec<Command> {
    let mut series = SeriesInstances::new();
    series.before_frame(graph, &mut Kinds, &windows.shown_charts(key));
    windows.draw(graph, &mut series, key, size).unwrap()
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

/// Windows on a graph of ten rows, with one window of two charts side by side, both in `link`.
fn two_charts(link: Option<u64>) -> (Windows, Graph, ChartId, WindowKey) {
    let (graph, rows) = graph(10, true).unwrap();
    let mut windows = Windows::new(&Bus::new());
    let left = windows.open(view(rows), chart(link));
    let right = windows.open(view(rows), chart(link));
    let next_to = first(&windows, left);
    windows
        .move_chart(right, first(&windows, right), left, right_of(next_to))
        .unwrap();
    (windows, graph, rows, left)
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
fn windows_open_and_close_and_keys_are_not_reused() {
    let (_, rows) = graph(10, false).unwrap();
    let mut windows = Windows::new(&Bus::new());
    let a = windows.open(view(rows), chart(None));
    let b = windows.open(view(rows), chart(None));
    assert_ne!(a, b, "two windows");
    assert_eq!(windows.keys(), vec![a, b]);
    assert!(windows.close(a), "an open window closes");
    assert!(!windows.close(a), "a closed window");
    assert!(windows.window(a).is_none(), "a closed window is gone");
    let c = windows.open(view(rows), chart(None));
    assert!(c != a && c != b, "a new window gets a new key: {c:?}");
    assert_eq!(windows.keys(), vec![b, c]);
}

#[test]
fn the_focused_window_follows_the_keyboard() {
    let (_, rows) = graph(10, false).unwrap();
    let mut windows = Windows::new(&Bus::new());
    let a = windows.open(view(rows), chart(None));
    let b = windows.open(view(rows), chart(None));
    assert_eq!(windows.focused(), None, "at first");
    windows.set_focused(a, true);
    assert_eq!(windows.focused(), Some(a), "a got it");
    windows.set_focused(b, false);
    assert_eq!(
        windows.focused(),
        Some(a),
        "b losing it doesn't take it from a"
    );
    windows.set_focused(b, true);
    assert_eq!(windows.focused(), Some(b), "b got it");
    windows.set_focused(b, false);
    assert_eq!(windows.focused(), None, "b lost it");
    windows.set_focused(WindowKey(9), true);
    assert_eq!(windows.focused(), None, "a window that isn't open");
    windows.set_focused(a, true);
    windows.close(a);
    assert_eq!(windows.focused(), None, "a closed");
}

#[test]
fn a_chart_moves_between_windows_with_its_link_and_view() {
    let (graph, rows) = graph(10, true).unwrap();
    let mut windows = Windows::new(&Bus::new());
    let a = windows.open(view(rows), chart(Some(1)));
    let b = windows.open(view(rows), chart(Some(2)));
    let c = windows.open(view(rows), chart(Some(3)));
    // A zoomed view, to see that it moves along.
    windows.input(&graph, c, &wheel(1.0, 124.0), ONE).unwrap();
    let zoomed = range(
        windows
            .window(c)
            .unwrap()
            .layout()
            .unwrap()
            .chart(first(&windows, c))
            .unwrap()
            .viewport,
    );
    assert!(zoomed.is_some(), "the wheel zoomed c");

    let moved = windows
        .move_chart(c, first(&windows, c), a, right_of(first(&windows, a)))
        .unwrap();
    assert_eq!(moved.closed, Some(c), "c had one chart, so it closed");
    assert_eq!(windows.keys(), vec![a, b]);
    let a_charts = charts(&windows, a);
    assert_eq!(a_charts.len(), 2, "a has both");
    assert_eq!(a_charts[1], moved.chart, "the moved chart is right of a's");
    let window = windows.window(a).unwrap();
    let state = window.layout().unwrap().chart(moved.chart).unwrap();
    assert_eq!(state.link, Some(LinkGroup(3)), "its link moved with it");
    assert_eq!(range(state.viewport), zoomed, "its viewport moved with it");

    let back = windows
        .move_chart(a, moved.chart, b, right_of(first(&windows, b)))
        .unwrap();
    assert_eq!(back.closed, None, "a keeps a chart, so it stays open");
    assert_eq!(charts(&windows, a).len(), 1, "a has one again");
    assert!(
        windows.window(a).unwrap().view(moved.chart).is_none(),
        "its view left a"
    );
    assert_eq!(charts(&windows, b).len(), 2, "b has two");
    assert!(
        windows.window(b).unwrap().view(back.chart).is_some(),
        "with a view"
    );
}

#[test]
fn a_refused_move_leaves_the_windows_as_they_were() {
    let (_, rows) = graph(10, false).unwrap();
    let mut windows = Windows::new(&Bus::new());
    let a = windows.open(view(rows), chart(None));
    let b = windows.open(view(rows), chart(None));
    let (in_a, in_b) = (first(&windows, a), first(&windows, b));
    let missing = WindowKey(7);
    let cases = [
        (
            "the same window",
            a,
            in_a,
            a,
            in_a,
            WindowError::SameWindow(a),
        ),
        (
            "from no window",
            missing,
            in_a,
            b,
            in_b,
            WindowError::NoSuchWindow(missing),
        ),
        (
            "to no window",
            a,
            in_a,
            missing,
            in_b,
            WindowError::NoSuchWindow(missing),
        ),
        (
            "no such chart",
            a,
            ChartId(5),
            b,
            in_b,
            WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(5))),
        ),
        (
            "beside no such chart",
            a,
            in_a,
            b,
            ChartId(6),
            WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(6))),
        ),
    ];
    for (case, from, chart, to, next_to, expected) in cases {
        let error = windows
            .move_chart(from, chart, to, right_of(next_to))
            .unwrap_err();
        assert_eq!(error, expected, "{case}");
        assert_eq!(windows.keys(), vec![a, b], "{case}: both still open");
        assert_eq!(charts(&windows, a), vec![in_a], "{case}: a as it was");
        assert_eq!(charts(&windows, b), vec![in_b], "{case}: b as it was");
    }
}

#[test]
fn a_refused_move_out_of_a_window_of_two_keeps_both_charts() {
    let (mut windows, _, rows, left) = two_charts(None);
    let other = windows.open(view(rows), chart(None));
    let before = charts(&windows, left);
    let error = windows
        .move_chart(left, before[1], other, right_of(ChartId(9)))
        .unwrap_err();
    assert_eq!(
        error,
        WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(9)))
    );
    assert_eq!(charts(&windows, left), before, "the chart stayed");
    assert!(
        windows.window(left).unwrap().view(before[1]).is_some(),
        "with its view"
    );
}

#[test]
fn a_moved_chart_leaves_its_pointer_and_focus_behind() {
    let (mut windows, mut graph, rows, left) = two_charts(Some(1));
    let other = windows.open(view(rows), chart(None));
    let ids = charts(&windows, left);
    let over = pointer(PointerAction::Moved, 320.0, 60.0);
    windows.input(&graph, left, &over, TWO).unwrap();
    let press = pointer(PointerAction::Pressed(Button::Primary), 320.0, 60.0);
    windows.input(&graph, left, &press, TWO).unwrap();
    assert_eq!(
        windows.window(left).unwrap().focus(),
        Some(ids[1]),
        "the right chart has the keys"
    );
    let moved = windows
        .move_chart(left, ids[1], other, right_of(first(&windows, other)))
        .unwrap();
    assert_eq!(
        windows.window(left).unwrap().focus(),
        Some(ids[0]),
        "the chart left keeps them"
    );
    let commands = draw(&mut windows, &mut graph, other, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        0,
        "the pointer was over the other window"
    );
    assert!(windows.window(other).unwrap().view(moved.chart).is_some());
}

#[test]
fn each_chart_and_window_keeps_its_own_viewport() {
    let (mut windows, graph, rows, left) = two_charts(None);
    let other = windows.open(view(rows), chart(None));
    let ids = charts(&windows, left);
    let viewport = |windows: &Windows, key, id| {
        range(
            windows
                .window(key)
                .unwrap()
                .layout()
                .unwrap()
                .chart(id)
                .unwrap()
                .viewport,
        )
    };
    assert!(
        windows
            .input(&graph, left, &wheel(1.0, 372.0), TWO)
            .unwrap(),
        "the wheel over the right chart"
    );
    assert_eq!(
        viewport(&windows, left, ids[0]),
        None,
        "the left chart didn't move"
    );
    assert!(
        viewport(&windows, left, ids[1]).is_some(),
        "the right one zoomed"
    );
    let in_other = first(&windows, other);
    assert_eq!(
        viewport(&windows, other, in_other),
        None,
        "nor did the other window"
    );
}

#[test]
fn keys_go_to_the_chart_last_clicked_in_each_window() {
    let (mut windows, graph, rows, left) = two_charts(None);
    let other = windows.open(view(rows), chart(None));
    let ids = charts(&windows, left);
    let viewport = |windows: &Windows, id| {
        range(
            windows
                .window(left)
                .unwrap()
                .layout()
                .unwrap()
                .chart(id)
                .unwrap()
                .viewport,
        )
    };
    let home = key(Key::Named(NamedKey::Home), KeyState::Pressed);
    assert_eq!(
        windows.window(left).unwrap().focus(),
        Some(ids[0]),
        "the first chart at first"
    );
    for id in &ids {
        // Zoom both charts.
        let x = if *id == ids[0] { 124.0 } else { 372.0 };
        windows.input(&graph, left, &wheel(1.0, x), TWO).unwrap();
    }
    windows
        .input(
            &graph,
            left,
            &pointer(PointerAction::Pressed(Button::Primary), 372.0, 60.0),
            TWO,
        )
        .unwrap();
    assert_eq!(
        windows.window(left).unwrap().focus(),
        Some(ids[1]),
        "the click focused the right chart"
    );
    assert_eq!(
        windows.window(other).unwrap().focus(),
        Some(first(&windows, other)),
        "not the other window's"
    );
    assert!(windows.input(&graph, left, &home, TWO).unwrap(), "Home");
    assert_eq!(
        viewport(&windows, ids[1]),
        None,
        "Home reset the focused chart"
    );
    assert!(viewport(&windows, ids[0]).is_some(), "and left the other");
}

#[test]
fn touches_go_to_the_chart_a_finger_is_on() {
    let (mut windows, graph, _, left) = two_charts(None);
    let ids = charts(&windows, left);
    let viewport = |windows: &Windows, id| {
        range(
            windows
                .window(left)
                .unwrap()
                .layout()
                .unwrap()
                .chart(id)
                .unwrap()
                .viewport,
        )
    };
    // Pixel 372 is the middle of the right chart, at 45 ns, and 200 pixels are 90 ns.
    let mut send = |phase, finger, x| {
        windows
            .input(&graph, left, &touch(phase, finger, x), TWO)
            .unwrap()
    };
    assert!(
        !send(TouchPhase::Moved, 1, 372.0),
        "a move without a touch goes nowhere"
    );
    assert!(!send(TouchPhase::Started, 1, 372.0), "a touch");
    assert!(send(TouchPhase::Moved, 1, 392.0), "a pan");
    // The second finger lands on the left chart, and the pinch stays on the right one.
    assert!(!send(TouchPhase::Started, 2, 232.0), "a second finger");
    assert!(send(TouchPhase::Moved, 2, 272.0), "a pinch");
    assert!(!send(TouchPhase::Ended, 1, 392.0), "a lift");
    assert!(!send(TouchPhase::Ended, 2, 272.0), "a lift");
    assert!(
        !send(TouchPhase::Moved, 2, 100.0),
        "a move after the fingers lifted"
    );
    assert_eq!(
        viewport(&windows, ids[0]),
        None,
        "the left chart didn't move"
    );
    let right = viewport(&windows, ids[1]).unwrap();
    assert!(
        right.1 - right.0 > 90,
        "the right chart panned and zoomed out: {right:?}"
    );
    assert_eq!(
        windows.window(left).unwrap().focus(),
        Some(ids[1]),
        "the touch focused the right chart"
    );
}

#[test]
fn linked_charts_in_a_window_follow_the_crosshair() {
    let (mut windows, mut graph, _, left) = two_charts(Some(1));
    windows
        .input(
            &graph,
            left,
            &pointer(PointerAction::Moved, 70.0, 60.0),
            TWO,
        )
        .unwrap();
    let commands = draw(&mut windows, &mut graph, left, TWO);
    // The left chart's two lines, and the right chart's vertical one.
    assert_eq!(crosshair_lines(&commands), 3, "{commands:?}");

    windows
        .input(
            &graph,
            left,
            &pointer(PointerAction::Moved, 320.0, 60.0),
            TWO,
        )
        .unwrap();
    let commands = draw(&mut windows, &mut graph, left, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        3,
        "over the right chart: {commands:?}"
    );

    windows
        .input(&graph, left, &pointer(PointerAction::Left, 0.0, 0.0), TWO)
        .unwrap();
    let commands = draw(&mut windows, &mut graph, left, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        0,
        "the pointer left: {commands:?}"
    );
}

#[test]
fn the_pointer_moving_over_and_off_a_chart_redraws() {
    let (mut windows, mut graph, _, left) = two_charts(None);
    let over = pointer(PointerAction::Moved, 70.0, 60.0);
    assert!(
        windows.input(&graph, left, &over, TWO).unwrap(),
        "over the left chart"
    );
    // Off the window while a button is held, which keeps the pointer's events coming.
    let off = pointer(PointerAction::Moved, 600.0, 60.0);
    assert!(
        windows.input(&graph, left, &off, TWO).unwrap(),
        "off every chart"
    );
    let commands = draw(&mut windows, &mut graph, left, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        0,
        "no crosshair left: {commands:?}"
    );
}

#[test]
fn a_press_that_stops_a_followed_crosshair_redraws() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let bus = Bus::new();
    let mut windows = Windows::new(&bus);
    let a = windows.open(view(rows), chart(Some(1)));
    let b = windows.open(view(rows), chart(Some(1)));
    let to_a = right_of(first(&windows, a));
    windows.move_chart(b, first(&windows, b), a, to_a).unwrap();
    let c = windows.open(view(rows), chart(Some(1)));
    windows
        .input(&graph, c, &pointer(PointerAction::Moved, 70.0, 60.0), ONE)
        .unwrap();
    deliver_all(&bus);
    assert!(windows.receive().0, "both charts of a follow c");
    // The press over a's left chart, where the pointer hadn't moved, gives it no crosshair,
    // and its linked chart stops following c's.
    let press = pointer(PointerAction::Pressed(Button::Primary), 70.0, 60.0);
    assert!(
        windows.input(&graph, a, &press, TWO).unwrap(),
        "the right chart changed"
    );
    let commands = draw(&mut windows, &mut graph, a, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        1,
        "the left chart still follows c: {commands:?}"
    );
}

#[test]
fn charts_in_no_group_follow_nothing() {
    let (mut windows, mut graph, _, left) = two_charts(None);
    windows
        .input(
            &graph,
            left,
            &pointer(PointerAction::Moved, 70.0, 60.0),
            TWO,
        )
        .unwrap();
    let commands = draw(&mut windows, &mut graph, left, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        2,
        "the left chart's alone: {commands:?}"
    );
}

#[test]
fn linked_charts_in_other_windows_follow_through_the_bus() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let bus = Bus::new();
    let mut windows = Windows::new(&bus);
    let a = windows.open(view(rows), chart(Some(1)));
    let b = windows.open(view(rows), chart(Some(1)));
    let c = windows.open(view(rows), chart(Some(2)));
    windows
        .input(&graph, a, &pointer(PointerAction::Moved, 70.0, 60.0), ONE)
        .unwrap();
    assert_eq!(
        windows.receive(),
        (false, Vec::new()),
        "nothing delivered yet"
    );
    deliver_all(&bus);
    assert_eq!(windows.receive(), (true, Vec::new()), "b follows");
    let lines = |windows: &mut Windows, graph: &mut Graph, key| {
        crosshair_lines(&draw(windows, graph, key, ONE))
    };
    assert_eq!(lines(&mut windows, &mut graph, b), 1, "b in a's group");
    assert_eq!(lines(&mut windows, &mut graph, c), 0, "c in another group");

    windows
        .input(&graph, a, &pointer(PointerAction::Left, 0.0, 0.0), ONE)
        .unwrap();
    deliver_all(&bus);
    assert!(windows.receive().0, "b stops following");
    assert_eq!(lines(&mut windows, &mut graph, b), 0, "the pointer left a");
}

/// Where the window `key` draws its first vertical crosshair line, if it draws one.
fn crosshair_x(windows: &mut Windows, graph: &mut Graph, key: WindowKey) -> Option<f32> {
    let commands = draw(windows, graph, key, ONE);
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
    let (mut graph, rows) = graph(10, true).unwrap();
    let bus = Bus::new();
    let mut windows = Windows::new(&bus);
    let a = windows.open(view(rows), chart(Some(1)));
    let b = windows.open(view(rows), chart(Some(1)));
    let send = |windows: &mut Windows, graph: &Graph, input| {
        windows.input(graph, a, &input, ONE).unwrap();
        deliver_all(&bus);
        windows.receive()
    };
    // Zoom in on the last rows, then rest the pointer near the left edge.
    send(
        &mut windows,
        &graph,
        pointer(PointerAction::Moved, 200.0, 60.0),
    );
    send(&mut windows, &graph, wheel(3.0, 200.0));
    send(
        &mut windows,
        &graph,
        pointer(PointerAction::Moved, 60.0, 60.0),
    );
    let zoomed = crosshair_x(&mut windows, &mut graph, b);
    assert!(zoomed.is_some(), "b follows a");
    let home = key(Key::Named(NamedKey::Home), KeyState::Pressed);
    assert!(send(&mut windows, &graph, home).0, "b follows a's new row");
    let shown_all = crosshair_x(&mut windows, &mut graph, b);
    assert!(
        shown_all.is_some() && shown_all != zoomed,
        "Home put a's crosshair on an earlier row: {zoomed:?} then {shown_all:?}"
    );
}

#[test]
fn a_chart_moved_from_under_the_pointer_takes_its_crosshair_away() {
    let (mut windows, mut graph, rows, left) = two_charts(Some(1));
    let bus = windows.bus.clone();
    let watching = windows.open(view(rows), chart(Some(1)));
    let target = windows.open(view(rows), chart(Some(1)));
    let ids = charts(&windows, left);
    let over = pointer(PointerAction::Moved, 320.0, 60.0);
    windows.input(&graph, left, &over, TWO).unwrap();
    deliver_all(&bus);
    windows.receive();
    assert!(
        crosshair_x(&mut windows, &mut graph, watching).is_some(),
        "at first"
    );

    windows
        .move_chart(left, ids[1], target, right_of(first(&windows, target)))
        .unwrap();
    let commands = draw(&mut windows, &mut graph, left, TWO);
    assert_eq!(
        crosshair_lines(&commands),
        0,
        "the chart left behind stops following: {commands:?}"
    );
    deliver_all(&bus);
    assert!(windows.receive().0, "the other windows stop following");
    assert_eq!(
        crosshair_x(&mut windows, &mut graph, watching),
        None,
        "nor in another"
    );

    // The pointer moves on over the chart left behind, which gets no `Left` for the moved one.
    let on = pointer(PointerAction::Moved, 70.0, 60.0);
    windows.input(&graph, left, &on, TWO).unwrap();
    let commands = draw(&mut windows, &mut graph, left, TWO);
    assert_eq!(crosshair_lines(&commands), 2, "its own: {commands:?}");
}

#[test]
fn moving_or_closing_the_last_chart_under_the_pointer_takes_its_crosshair_away() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let bus = Bus::new();
    let mut windows = Windows::new(&bus);
    let watching = windows.open(view(rows), chart(Some(1)));
    let over = pointer(PointerAction::Moved, 70.0, 60.0);
    for closes in [true, false] {
        let a = windows.open(view(rows), chart(Some(1)));
        windows.input(&graph, a, &over, ONE).unwrap();
        deliver_all(&bus);
        windows.receive();
        assert!(
            crosshair_x(&mut windows, &mut graph, watching).is_some(),
            "{closes}"
        );
        if closes {
            windows.close(a);
        } else {
            let to = right_of(first(&windows, watching));
            windows
                .move_chart(a, first(&windows, a), watching, to)
                .unwrap();
        }
        deliver_all(&bus);
        windows.receive();
        // The moved chart sits beside `watching`'s own, which would still follow it.
        let size = if closes { ONE } else { TWO };
        let lines = crosshair_lines(&draw(&mut windows, &mut graph, watching, size));
        assert_eq!(lines, 0, "closes: {closes}");
    }
}

#[test]
fn a_window_skips_the_crosshairs_it_published() {
    let (graph, rows) = graph(10, true).unwrap();
    let bus = Bus::new();
    let mut windows = Windows::new(&bus);
    let a = windows.open(view(rows), chart(Some(1)));
    windows
        .input(&graph, a, &pointer(PointerAction::Moved, 70.0, 60.0), ONE)
        .unwrap();
    deliver_all(&bus);
    assert_eq!(windows.receive(), (false, Vec::new()), "a's own");
}

#[test]
fn crosshairs_from_plugins_reach_every_window_and_garbage_is_skipped() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let bus = Bus::new();
    let mut windows = Windows::new(&bus);
    let a = windows.open(view(rows), chart(Some(1)));
    let b = windows.open(view(rows), chart(None));
    let message = |group: Option<u64>| Crosshair {
        source: "example.panel".into(),
        group,
        at: Some(CrosshairAt {
            time: Timestamp(30),
            price: Some(1.0),
        }),
    };
    bus.publish(Crosshair::TOPIC, vec![0xc1]).unwrap();
    bus.publish(Crosshair::TOPIC, message(None).encode().unwrap())
        .unwrap();
    deliver_all(&bus);
    assert_eq!(
        windows.receive(),
        (false, Vec::new()),
        "garbage, and no group"
    );
    bus.publish(Crosshair::TOPIC, message(Some(1)).encode().unwrap())
        .unwrap();
    deliver_all(&bus);
    assert!(windows.receive().0, "group 1");
    let mut lines = |key| crosshair_lines(&draw(&mut windows, &mut graph, key, ONE));
    assert_eq!(lines(a), 1, "a's chart is in group 1");
    assert_eq!(lines(b), 0, "b's is in none");
}

#[test]
fn a_symbol_follows_its_group_across_windows() {
    let (_, rows) = graph(10, false).unwrap();
    let bus = Bus::new();
    let mut windows = Windows::new(&bus);
    let a = windows.open(view(rows), chart(Some(1)));
    let b = windows.open(view(rows), chart(Some(1)));
    let c = windows.open(view(rows), chart(None));
    let in_a = first(&windows, a);
    let changed = windows.set_symbol(a, in_a, "BTCUSDT").unwrap();
    assert_eq!(
        changed,
        vec![SymbolChanged {
            window: a,
            chart: in_a,
            old: None
        }]
    );
    deliver_all(&bus);
    let (redraw, changed) = windows.receive();
    assert!(redraw, "b changed");
    let in_b = first(&windows, b);
    assert_eq!(
        changed,
        vec![SymbolChanged {
            window: b,
            chart: in_b,
            old: None
        }],
        "b alone: a skips its own, and c is in no group"
    );
    let symbol = |key| {
        let window = windows.window(key).unwrap();
        window.layout().unwrap().charts()[0].1.symbol.clone()
    };
    assert_eq!(symbol(b).as_deref(), Some("BTCUSDT"));
    assert_eq!(symbol(c), None);

    assert_eq!(
        windows
            .set_symbol(c, first(&windows, c), "ETHUSDT")
            .unwrap()
            .len(),
        1,
        "c's own chart"
    );
    deliver_all(&bus);
    assert_eq!(
        windows.receive(),
        (false, Vec::new()),
        "c is in no group, so nothing went out"
    );

    let missing = WindowKey(9);
    assert_eq!(
        windows.set_symbol(missing, in_a, "X"),
        Err(WindowError::NoSuchWindow(missing))
    );
    assert_eq!(
        windows.set_symbol(a, ChartId(8), "X"),
        Err(WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(
            8
        ))))
    );
}

#[test]
fn a_symbol_from_a_plugin_sets_the_group_and_garbage_is_skipped() {
    let (_, rows) = graph(10, false).unwrap();
    let bus = Bus::new();
    let mut windows = Windows::new(&bus);
    let a = windows.open(view(rows), chart(Some(4)));
    bus.publish(SymbolChange::TOPIC, vec![0xc1]).unwrap();
    let change = |group: Option<u64>| SymbolChange {
        source: "example.watchlist".into(),
        group,
        symbol: "SOL".into(),
    };
    bus.publish(SymbolChange::TOPIC, change(None).encode().unwrap())
        .unwrap();
    bus.publish(SymbolChange::TOPIC, change(Some(5)).encode().unwrap())
        .unwrap();
    deliver_all(&bus);
    assert_eq!(
        windows.receive(),
        (false, Vec::new()),
        "nothing for group 4"
    );
    bus.publish(SymbolChange::TOPIC, change(Some(4)).encode().unwrap())
        .unwrap();
    deliver_all(&bus);
    let in_a = first(&windows, a);
    assert_eq!(
        windows.receive(),
        (
            true,
            vec![SymbolChanged {
                window: a,
                chart: in_a,
                old: None
            }]
        )
    );
}

#[test]
fn a_window_draws_its_charts_and_the_dividers_between_them() {
    let (mut windows, mut graph, rows, left) = two_charts(None);
    let single = windows.open(view(rows), chart(None));
    let commands = draw(&mut windows, &mut graph, left, TWO);
    assert_eq!(divider_lines(&commands), 1, "one divider: {commands:?}");
    let legends = commands
        .iter()
        .filter(|command| {
            matches!(command, Command::Text { content, .. } if content.starts_with("close "))
        })
        .count();
    assert_eq!(legends, 2, "a legend for each chart");
    let commands = draw(&mut windows, &mut graph, single, ONE);
    assert_eq!(divider_lines(&commands), 0, "one chart: {commands:?}");
    assert!(
        draw(&mut windows, &mut graph, WindowKey(9), ONE).is_empty(),
        "no such window"
    );
    assert!(
        !windows
            .input(&graph, WindowKey(9), &wheel(1.0, 124.0), ONE)
            .unwrap(),
        "input to no such window"
    );
}

#[test]
fn window_errors_explain_themselves() {
    let layout = WindowError::Layout(ChartLayoutError::LastChart);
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
    ];
    for (error, message, has_source) in cases {
        assert_eq!(error.to_string(), message);
        assert_eq!(error.source().is_some(), has_source, "{message}");
    }
}

#[test]
fn the_windows_save_and_open_again_with_their_keys_and_charts() {
    let (mut windows, mut graph, rows, left) = two_charts(Some(1));
    let other = windows.open(view(rows), chart(None));
    let right = charts(&windows, left)[1];
    windows
        .input(&graph, left, &wheel(1.0, 372.0), TWO)
        .unwrap();
    let saved = windows.saved();
    let keys: Vec<u64> = saved.iter().map(|window| window.key).collect();
    assert_eq!(keys, [left.0, other.0], "every window, by key");
    let zoomed = saved[0]
        .layout
        .as_ref()
        .unwrap()
        .chart(right)
        .unwrap()
        .viewport;
    assert!(zoomed.is_some(), "the zoomed chart's range");

    let mut restored = Windows::new(&Bus::new());
    let replaced = restored.open(view(rows), chart(None));
    restored.set_focused(replaced, true);
    let mut asked = Vec::new();
    restored
        .restore(&saved, |key, id, state| {
            asked.push((key, id, state.link));
            view(rows)
        })
        .unwrap();
    assert_eq!(restored.saved(), saved, "the same windows");
    assert_eq!(restored.keys(), [left, other], "with their keys");
    assert_eq!(
        restored.focused(),
        None,
        "the window that had the keyboard closed"
    );
    let first_chart = charts(&windows, left)[0];
    let in_other = first(&windows, other);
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
        draw(&mut restored, &mut graph, left, TWO),
        draw(&mut windows, &mut graph, left, TWO),
        "the restored window draws the saved ranges"
    );
    let next = restored.open(view(rows), chart(None));
    assert!(
        next > other,
        "a new window's key is above the saved ones: {next:?}"
    );
}

#[test]
fn a_refused_restore_leaves_the_windows_as_they_were() {
    let (_, rows) = graph(10, false).unwrap();
    let mut windows = Windows::new(&Bus::new());
    let open = windows.open(view(rows), chart(None));
    let layout = windows.window(open).unwrap().layout().cloned();
    let saved = |key| SavedWindow {
        key,
        layout: layout.clone(),
        panels: Vec::new(),
        theme: SavedTheme::new(),
        chart_themes: BTreeMap::new(),
    };
    assert_eq!(
        windows.restore(&[saved(2), saved(2)], |_, _, _| view(rows)),
        Err(WindowError::Saved(WindowsError::DuplicateWindow(2))),
        "a key twice"
    );
    assert_eq!(
        windows.restore(&[saved(2), saved(MAX_WINDOW_KEY)], |_, _, _| view(rows)),
        Err(WindowError::Saved(WindowsError::KeyTooHigh(MAX_WINDOW_KEY))),
        "a key at the bound"
    );
    let empty = SavedWindow {
        layout: None,
        ..saved(3)
    };
    assert_eq!(
        windows.restore(&[empty], |_, _, _| view(rows)),
        Err(WindowError::Saved(WindowsError::EmptyWindow(3))),
        "a window that shows nothing"
    );
    assert_eq!(windows.keys(), [open], "still the window that was open");
}

#[test]
fn past_the_highest_key_open_takes_the_lowest_free_one() {
    let (_, rows) = graph(10, false).unwrap();
    let mut windows = Windows::new(&Bus::new());
    windows.open(view(rows), chart(None));
    let mut saved = windows.saved();
    saved[0].key = MAX_WINDOW_KEY - 1;
    windows.restore(&saved, |_, _, _| view(rows)).unwrap();
    assert_eq!(
        windows.keys(),
        [WindowKey(MAX_WINDOW_KEY - 1)],
        "the highest key"
    );
    let next = [
        windows.open(view(rows), chart(None)),
        windows.open(view(rows), chart(None)),
    ];
    assert_eq!(
        next,
        [WindowKey(0), WindowKey(1)],
        "the lowest free keys, as none is left above"
    );
    windows.close(WindowKey(0));
    assert_eq!(
        windows.open(view(rows), chart(None)),
        WindowKey(0),
        "a gap is filled"
    );
    assert_eq!(
        windows.open(view(rows), chart(None)),
        WindowKey(2),
        "then the key after the last"
    );
    assert_eq!(
        check_windows(&windows.saved()),
        Ok(()),
        "every key it gave saves"
    );
}

#[test]
fn the_pointer_doesnt_change_what_saves() {
    let (mut graph, rows) = graph(10, true).unwrap();
    let mut windows = Windows::new(&Bus::new());
    let key = windows.open(view(rows), chart(Some(1)));
    let saved = windows.saved();
    windows
        .input(
            &graph,
            key,
            &pointer(PointerAction::Moved, 124.0, 60.0),
            ONE,
        )
        .unwrap();
    draw(&mut windows, &mut graph, key, ONE);
    assert_eq!(windows.saved(), saved, "the crosshair isn't saved");
    let zoomed = windows.input(&graph, key, &wheel(1.0, 124.0), ONE).unwrap();
    assert!(zoomed, "the wheel zoomed");
    assert_ne!(windows.saved(), saved, "a zoom changes what saves");
}

#[test]
fn a_restored_window_saves_its_panels_again() {
    let (_, rows) = graph(10, false).unwrap();
    let mut windows = Windows::new(&Bus::new());
    let open = windows.open(view(rows), chart(None));
    let mut saved = windows.saved();
    assert_eq!(saved[0].panels, [], "a window the app opened has no panels");
    saved[0].panels = vec![NodeId::from_index(4)];
    windows.restore(&saved, |_, _, _| view(rows)).unwrap();
    assert_eq!(windows.saved(), saved, "the panels came back");
    assert_eq!(windows.keys(), [open]);
}

#[test]
fn a_window_with_panels_stays_open_without_charts() {
    let (mut graph, rows) = graph(10, false).unwrap();
    let mut windows = Windows::new(&Bus::new());
    let a = windows.open(view(rows), chart(None));
    let b = windows.open(view(rows), chart(Some(2)));
    let mut saved = windows.saved();
    saved[1].panels = vec![NodeId::from_index(4)];
    windows.restore(&saved, |_, _, _| view(rows)).unwrap();

    let moved = windows
        .move_chart(b, first(&windows, b), a, right_of(first(&windows, a)))
        .unwrap();
    assert_eq!(moved.closed, None, "b holds a panel, so it stays open");
    assert_eq!(windows.keys(), [a, b]);
    let window = windows.window(b).unwrap();
    assert_eq!(window.layout(), None, "with no chart");
    assert_eq!(window.focus(), None, "nor a chart for keys");
    assert_eq!(window.panels(), [NodeId::from_index(4)]);
    assert_eq!(
        draw(&mut windows, &mut graph, b, ONE),
        [],
        "it draws nothing"
    );
    let home = key(Key::Named(NamedKey::Home), KeyState::Pressed);
    assert!(
        !windows.input(&graph, b, &home, ONE).unwrap(),
        "keys go nowhere"
    );
    let over = pointer(PointerAction::Moved, 124.0, 60.0);
    assert!(
        !windows.input(&graph, b, &over, ONE).unwrap(),
        "nor the pointer"
    );
    let saved = windows.saved();
    assert_eq!(
        (saved[1].key, &saved[1].layout),
        (b.0, &None),
        "it saves with no layout"
    );

    // Wherever `beside` says, a chart moved in is the window's only chart.
    let back = windows
        .move_chart(a, moved.chart, b, right_of(ChartId(9)))
        .unwrap();
    assert_eq!(back.closed, None, "a keeps its chart");
    let window = windows.window(b).unwrap();
    assert_eq!(charts(&windows, b), [back.chart], "b has the chart again");
    assert_eq!(window.focus(), Some(back.chart), "and it has the keys");
    let state = window.layout().unwrap().chart(back.chart).unwrap();
    assert_eq!(state.link, Some(LinkGroup(2)), "its link came along");
    assert_eq!(
        windows.move_chart(a, ChartId(9), b, right_of(back.chart)),
        Err(WindowError::Layout(ChartLayoutError::NoSuchChart(ChartId(
            9
        )))),
        "a has no chart 9"
    );
}

mod theme;

#[test]
fn a_window_shows_the_graph_charts_of_its_views() {
    let (mut windows, _, shown, left) = two_charts(None);
    assert_eq!(
        windows.shown_charts(left),
        [shown, shown],
        "both views show the one chart"
    );
    let other = windows.open(view(ChartId(9)), chart(None));
    assert_eq!(windows.shown_charts(other), [ChartId(9)]);
    assert!(
        windows.shown_charts(WindowKey(99)).is_empty(),
        "no such window"
    );
}
