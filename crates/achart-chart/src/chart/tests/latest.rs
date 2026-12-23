//! Tests of a chart that shows the newest rows at a fixed bar width (#851).

use achart_core::{Change, Timestamp};
use achart_draw::Command;
use achart_draw::input::{Button, Key, KeyState, NamedKey, PointerAction, TouchPhase};
use achart_draw::theme::Theme;
use achart_view::{AxisMargins, AxisSide, ChartRange, Latest, YAxis};
use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{
    Context, Dataset, Graph, Node, NodeDescription, NodeError, NodeInput, SIZE, Schema, ShownChart,
    Size, TEN_PX, lines, plot_right, sessions,
};
use crate::testing::{PANE, chart, key, line, pointer, range, touch, wheel};

/// A source that sends the changes a test queues.
#[derive(Debug)]
struct Live {
    schema: Schema,
    queue: Rc<RefCell<Vec<Change>>>,
}

impl Node for Live {
    fn inputs(&self) -> Vec<Schema> {
        Vec::new()
    }

    fn outputs(&self) -> Vec<Schema> {
        vec![self.schema.clone()]
    }

    fn update(
        &mut self,
        _context: &mut Context<'_>,
        _inputs: &[NodeInput<'_>],
    ) -> Result<Vec<Vec<Change>>, NodeError> {
        Ok(vec![self.queue.borrow_mut().drain(..).collect()])
    }
}

/// A chart with a line of the closes of a [`Live`] source.
struct LiveChart {
    graph: Graph,
    chart: ShownChart,
    source: achart_core::NodeId,
    queue: Rc<RefCell<Vec<Change>>>,
    now: i64,
}

/// Rows at `times`, whose close is their time.
fn closes(times: impl IntoIterator<Item = i64>) -> Dataset {
    use achart_core::{Column, ColumnValues};

    let times: Vec<i64> = times.into_iter().collect();
    let close = times.iter().map(|&time| f64_of(time)).collect();
    let time = times.into_iter().map(Timestamp).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(time)),
            Column::new("close", ColumnValues::F64(close)),
        ],
        Some("time"),
    )
    .unwrap()
}

fn f64_of(time: i64) -> f64 {
    f64::from(i32::try_from(time).unwrap())
}

impl LiveChart {
    /// The rows at 0, 10, … 90 in bars 20 pixels wide with one bar of room, so the 200 pixels of
    /// the plot show 100 ns up to 10 ns after the newest row.
    fn new() -> Self {
        Self::with_rows((0..10).map(|row| row * 10))
    }

    fn with_rows(times: impl IntoIterator<Item = i64>) -> Self {
        let queue = Rc::new(RefCell::new(Vec::new()));
        let mut graph = Graph::new();
        let first = closes(times);
        let description = NodeDescription {
            kind: "live".into(),
            settings: Vec::new(),
            settings_version: 1,
        };
        let live = Live {
            schema: first.schema(),
            queue: Rc::clone(&queue),
        };
        let source = graph.add_node(Box::new(live), description);
        let (id, _) = chart(&mut graph, source, &["close"]).unwrap();
        let mut chart = ShownChart::new(id);
        chart.chart.range = latest(20.0, 1.0);
        let mut live = Self {
            graph,
            chart,
            source,
            queue,
            now: 0,
        };
        live.send(Change::Reset(first));
        live
    }

    fn send(&mut self, change: Change) {
        self.queue.borrow_mut().push(change);
        self.graph.wake(self.source);
        self.now += 1;
        self.graph.step(Timestamp(self.now)).unwrap();
    }

    fn append(&mut self, time: i64) {
        self.send(Change::Append(closes([time])));
    }

    fn draw_measured(&mut self) -> Vec<Command> {
        self.chart
            .draw_measured(&mut self.graph, SIZE, &Theme::default(), &TEN_PX)
            .unwrap()
    }

    /// The range of times it shows, in nanoseconds.
    fn shown(&self) -> Option<(i64, i64)> {
        range(self.chart.shown(&self.graph))
    }

    fn drag(&mut self, from: f32, to: f32) {
        for (action, x) in [
            (PointerAction::Pressed(Button::Primary), from),
            (PointerAction::Moved, from),
            (PointerAction::Moved, to),
            (PointerAction::Released(Button::Primary), to),
        ] {
            self.chart
                .input(&self.graph, &pointer(action, x, 50.0), SIZE)
                .unwrap();
        }
    }
}

fn latest(bar_width: f64, room: f64) -> ChartRange {
    ChartRange::Latest(Latest::new(bar_width, room).unwrap())
}

#[test]
fn a_new_bar_comes_into_view_and_the_range_stays_as_it_was() {
    let mut live = LiveChart::new();
    assert_eq!(live.shown(), Some((0, 100)));
    let commands = live.chart.draw(&mut live.graph, SIZE).unwrap();
    // The plot ends at pixel 224, and the newest row is one bar before it.
    assert_eq!(lines(&commands)[0].last().map(|end| end.x), Some(204.0));

    live.append(100);
    assert_eq!(live.shown(), Some((10, 110)), "one bar later");
    let commands = live.chart.draw(&mut live.graph, SIZE).unwrap();
    assert_eq!(lines(&commands)[0].last().map(|end| end.x), Some(204.0));
    assert_eq!(
        live.chart.chart.range,
        latest(20.0, 1.0),
        "nothing to save changed"
    );
}

#[test]
fn a_forming_bar_draws_only_the_series_that_reads_it() {
    let mut live = LiveChart::new();
    let quiet_times = (0..10).map(|row| row * 10).collect();
    let quiet_rows = crate::testing::rows(&mut live.graph, quiet_times).unwrap();
    let quiet_series = line(quiet_rows, "half", live.chart.id);
    live.graph.add_series(quiet_series).unwrap();
    live.send(Change::UpdateLast(closes([90])));
    live.chart.draw(&mut live.graph, SIZE).unwrap();
    let before = live.chart.draws();
    live.chart.draw(&mut live.graph, SIZE).unwrap();
    assert_eq!(live.chart.draws(), before, "nothing changed");

    live.send(Change::UpdateLast(closes([90])));
    live.chart.draw(&mut live.graph, SIZE).unwrap();
    assert_eq!(live.chart.draws(), before + 1, "one series has a new row");
}

#[test]
fn panning_back_in_time_stops_following_until_the_newest_bar_is_back() {
    let mut live = LiveChart::new();
    // Dragging 20 pixels moves the chart one bar, which uses up its one bar of room.
    live.drag(100.0, 120.0);
    assert_eq!(live.shown(), Some((-10, 90)));
    assert_eq!(live.chart.chart.range, latest(20.0, 0.0), "at the edge");

    live.drag(100.0, 102.0);
    assert!(
        matches!(live.chart.chart.range, ChartRange::Fixed(_)),
        "the newest bar is out of view"
    );
    live.append(100);
    assert_eq!(live.shown(), Some((-11, 89)), "a new bar moves nothing");

    live.drag(102.0, 60.0);
    assert_eq!(live.shown(), Some((10, 110)));
    live.append(110);
    assert_eq!(live.shown(), Some((20, 120)), "it follows again");
}

#[test]
fn a_zoom_follows_at_its_new_bar_width() {
    let mut live = LiveChart::new();
    // Around the newest bar, which stays where it is.
    live.chart
        .input(&live.graph, &wheel(-1.0, 204.0), SIZE)
        .unwrap();
    let ChartRange::Latest(zoomed) = live.chart.chart.range else {
        panic!("still following: {:?}", live.chart.chart.range);
    };
    assert!(zoomed.bar_width() < 20.0, "more bars: {zoomed:?}");
    let (_, end) = live.shown().unwrap();
    live.append(100);
    assert_eq!(live.shown().unwrap().1, end + 10, "it follows");

    // Zooming in around the left edge pushes the newest bar out on the right.
    for _ in 0..4 {
        live.chart
            .input(&live.graph, &wheel(1.0, 24.0), SIZE)
            .unwrap();
    }
    assert!(
        matches!(live.chart.chart.range, ChartRange::Fixed(_)),
        "{:?}",
        live.chart.chart.range
    );
}

#[test]
fn a_pinch_follows_and_a_still_finger_changes_nothing() {
    let mut live = LiveChart::new();
    let touches = [
        (TouchPhase::Started, 1, 104.0),
        (TouchPhase::Started, 2, 204.0),
        (TouchPhase::Moved, 2, 204.0),
    ];
    for (phase, finger, x) in touches {
        live.chart
            .input(&live.graph, &touch(phase, finger, x), SIZE)
            .unwrap();
    }
    assert_eq!(live.chart.chart.range, latest(20.0, 1.0), "nothing moved");
    // The fingers move half as far apart, with the newest bar under the second.
    live.chart
        .input(&live.graph, &touch(TouchPhase::Moved, 1, 154.0), SIZE)
        .unwrap();
    let ChartRange::Latest(pinched) = live.chart.chart.range else {
        panic!("still following: {:?}", live.chart.chart.range);
    };
    assert!(
        (pinched.bar_width() - 10.0).abs() < 0.2,
        "half as wide: {pinched:?}"
    );
}

#[test]
fn home_shows_every_row_and_says_whether_it_changed_anything() {
    let mut live = LiveChart::new();
    let home = key(Key::Named(NamedKey::Home), KeyState::Pressed);
    let changed = live.chart.input(&live.graph, &home, SIZE);
    assert_eq!(changed, Ok(true));
    assert_eq!(live.chart.chart.range, ChartRange::All);
    let changed = live.chart.input(&live.graph, &home, SIZE);
    assert_eq!(changed, Ok(false), "it did already");
}

#[test]
fn a_resize_and_older_rows_keep_the_bars_as_wide() {
    let mut live = LiveChart::new();
    let wider = Size::new(SIZE.width + 100, SIZE.height);
    let shown = live.chart.view.viewport(
        &live.graph,
        (live.chart.id, &live.chart.chart),
        wider.area(),
    );
    assert_eq!(range(shown), Some((-50, 100)), "five bars more");

    live.send(Change::Reset(closes((-90..10).map(|row| row * 10))));
    assert_eq!(live.shown(), Some((0, 100)), "older rows move nothing");
}

#[test]
fn it_shows_every_row_until_there_is_a_bar_width() {
    let mut live = LiveChart::with_rows([]);
    assert_eq!(live.shown(), None, "no rows");
    live.append(0);
    assert_eq!(live.shown(), Some((0, 1)), "one row");
    live.append(10);
    assert_eq!(live.shown(), Some((-80, 20)), "two");
    assert_eq!(live.chart.chart.range, latest(20.0, 1.0));
}

#[test]
fn the_series_the_crosshair_snaps_to_says_which_bar_is_newest() {
    let mut live = LiveChart::new();
    // An indicator drawn ahead of the bars.
    let ahead = crate::testing::rows(&mut live.graph, (0..20).map(|row| row * 10).collect());
    let ahead = live
        .graph
        .add_series(line(ahead.unwrap(), "half", live.chart.id))
        .unwrap();
    live.append(100);
    assert_eq!(live.shown(), Some((10, 110)), "the first series' newest");
    live.chart.view.snap_to(Some(ahead));
    assert_eq!(live.shown(), Some((100, 200)), "the picked one's");
}

#[test]
fn closed_time_takes_no_bars() {
    let mut live = LiveChart::with_rows([0, 10, 20, 30, 1000, 1010, 1020]);
    live.chart
        .view
        .set_sessions(sessions(&[(0, 40), (1000, 1040)]))
        .unwrap();
    live.chart.chart.range = latest(40.0, 1.0);
    // Five bars of 40 pixels: 1020 with one of room, 1010, 1000 and then 30.
    assert_eq!(live.shown(), Some((20, 1030)));
    live.drag(100.0, 60.0);
    assert_eq!(live.chart.chart.range, latest(40.0, 2.0), "panned a bar");
}

#[test]
fn an_axis_with_margins_keeps_its_place_as_the_range_moves() {
    let mut live = LiveChart::new();
    // As volume under the price: a hidden axis over the lowest fifth of the pane.
    let panes = &mut live.chart.chart.panes;
    let volume = panes.add_axis(PANE, AxisSide::Hidden).unwrap();
    let margins = AxisMargins {
        top: 0.8,
        bottom: 0.0,
    };
    let axis = *panes.axis(volume).unwrap();
    panes.set_axis(YAxis { margins, ..axis }).unwrap();
    let mut series = line(live.source, "close", live.chart.id);
    series.placements[0].axis = volume;
    live.graph.add_series(series).unwrap();

    for newest in [90, 100, 110, 120] {
        if newest > 90 {
            live.append(newest);
        }
        let commands = live.chart.draw(&mut live.graph, SIZE).unwrap();
        let spans: Vec<(f32, f32)> = lines(&commands)
            .into_iter()
            .map(|line| {
                let in_view = line
                    .iter()
                    .filter(|point| (24.0..=224.0).contains(&point.x));
                in_view.fold((f32::MAX, f32::MIN), |(top, bottom), point| {
                    (top.min(point.y), bottom.max(point.y))
                })
            })
            .collect();
        // The plot runs from pixel 24 down to 124.
        assert_eq!(spans.len(), 2, "both series at {newest}");
        assert!(spans[0].0 < 25.0, "the price fills the pane: {spans:?}");
        assert!(
            (spans[1].0 - 104.0).abs() < 1e-3 && spans[1].1 <= 124.0,
            "volume keeps to the lowest fifth at {newest}: {spans:?}"
        );
    }
}

#[test]
fn a_measured_draw_settles_the_range_and_the_gutter_in_one_frame() {
    // The labels are wider than the gutter a new view starts with, so the first pass changes the
    // plot's width, and with it the range.
    let mut live = LiveChart::with_rows((0..200).map(|row| row * 1_000));
    let first = live.draw_measured();
    let newest = lines(&first)[0].last().unwrap().x;
    assert!(
        (plot_right(&first) - newest - 20.0).abs() < 1e-3,
        "one bar of room beside the gutter it drew: {newest}"
    );
    assert_eq!(live.draw_measured(), first, "nothing left to correct");
}

#[test]
fn a_gutter_that_shrinks_and_grows_back_shows_the_same_every_frame() {
    // The nine newest closes have one digit and those before them seven. Beside narrow labels the
    // plot shows some of the wide ones, and beside wide labels it shows none.
    let mut live = LiveChart::with_rows((0..20).map(|row| row * 10));
    let rows = live.graph.output(live.source.output(0)).unwrap().clone();
    let closes = (0..20)
        .map(|row| {
            if row < 11 {
                1_000_000.0
            } else {
                f64::from(row - 10)
            }
        })
        .collect();
    let mut columns = rows.columns().to_vec();
    columns[1].values = achart_core::ColumnValues::F64(closes);
    live.send(Change::Reset(Dataset::new(columns, Some("time")).unwrap()));
    let first = live.draw_measured();
    // Past two waits of a gutter that wants to shrink.
    for frame in 1..80 {
        assert_eq!(live.draw_measured(), first, "frame {frame}");
    }
}
