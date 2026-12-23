use alloc::vec;
use alloc::vec::Vec;

use achart_core::Timestamp;

use super::{
    Area, Beside, Chart, ChartId, ChartLayout, ChartLayoutError, Direction, Divider, LayoutNode,
    LinkGroup, Place, Split, SplitChild, SplitId,
};
use crate::panes::PaneLayout;
use crate::range::ChartRange;
use crate::scale::Span;
use crate::viewport::Viewport;

fn plain() -> Chart {
    Chart {
        range: ChartRange::Fixed(Viewport::new(Timestamp(0), Timestamp(100)).unwrap()),
        panes: PaneLayout::default(),
        link: None,
    }
}

fn leaf(id: u64) -> LayoutNode {
    LayoutNode::Chart {
        id: ChartId(id),
        chart: plain(),
    }
}

fn beside(next_to: ChartId, direction: Direction, place: Place) -> Beside {
    Beside {
        next_to,
        direction,
        place,
    }
}

fn child(share: f64, node: LayoutNode) -> SplitChild {
    SplitChild { share, node }
}

fn split(id: u64, direction: Direction, children: Vec<SplitChild>) -> LayoutNode {
    LayoutNode::Split(Split {
        id: SplitId(id),
        direction,
        children,
    })
}

/// A window of 512 by 256 pixels, so the areas of `nested` come out exact.
fn window() -> Area {
    Area {
        x: Span::new(0.0, 512.0),
        y: Span::new(0.0, 256.0),
    }
}

fn area(x: (f64, f64), y: (f64, f64)) -> Area {
    Area {
        x: Span::new(x.0, x.1),
        y: Span::new(y.0, y.1),
    }
}

fn ids(layout: &ChartLayout) -> Vec<u64> {
    layout.charts().iter().map(|(id, _)| id.0).collect()
}

/// Charts 0 and 1 side by side, 1 split into 2 above 3: split 10 across, split 11 down.
fn nested() -> ChartLayout {
    let right = split(
        11,
        Direction::TopToBottom,
        vec![child(1.0, leaf(2)), child(3.0, leaf(3))],
    );
    ChartLayout::new(split(
        10,
        Direction::LeftToRight,
        vec![child(1.0, leaf(0)), child(3.0, leaf(1)), child(4.0, right)],
    ))
    .unwrap()
}

/// Split 5 across two nodes, with their shares.
fn two(first: (f64, LayoutNode), second: (f64, LayoutNode)) -> LayoutNode {
    let children = vec![child(first.0, first.1), child(second.0, second.1)];
    split(5, Direction::LeftToRight, children)
}

/// Trees that break a rule of `ChartLayout::new`, with the error each gives.
fn bad_trees() -> Vec<(LayoutNode, ChartLayoutError, &'static str)> {
    let inner = split(
        5,
        Direction::TopToBottom,
        vec![child(1.0, leaf(1)), child(1.0, leaf(2))],
    );
    let at_max = split(
        u64::MAX,
        Direction::LeftToRight,
        vec![child(1.0, leaf(0)), child(1.0, leaf(1))],
    );
    let lonely = split(5, Direction::LeftToRight, vec![child(1.0, leaf(0))]);
    vec![
        (
            lonely,
            ChartLayoutError::LonelySplit(SplitId(5)),
            "a split of one",
        ),
        (
            two((0.0, leaf(0)), (1.0, leaf(1))),
            ChartLayoutError::InvalidShare,
            "a share of zero",
        ),
        (
            two((f64::NAN, leaf(0)), (1.0, leaf(1))),
            ChartLayoutError::InvalidShare,
            "a NaN share",
        ),
        (
            two((f64::MAX, leaf(0)), (f64::MAX, leaf(1))),
            ChartLayoutError::InvalidShare,
            "shares adding up to infinity",
        ),
        (
            two((1.0, leaf(0)), (1.0, leaf(0))),
            ChartLayoutError::DuplicateChart(ChartId(0)),
            "a chart id twice",
        ),
        (
            two((1.0, leaf(0)), (1.0, inner)),
            ChartLayoutError::DuplicateSplit(SplitId(5)),
            "a split id twice",
        ),
        (at_max, ChartLayoutError::OutOfIds, "a split id of u64::MAX"),
    ]
}

#[test]
fn new_checks_the_tree() {
    for (root, expected, case) in bad_trees() {
        assert_eq!(ChartLayout::new(root), Err(expected), "{case}");
    }
    let layout = nested();
    assert_eq!(
        ChartLayout::new(layout.root().clone()),
        Ok(layout),
        "a valid tree"
    );
}

#[test]
fn split_ids_handed_out_are_above_every_loaded_one() {
    let mut layout = ChartLayout::new(split(
        7,
        Direction::LeftToRight,
        vec![child(1.0, leaf(0)), child(1.0, leaf(40))],
    ))
    .unwrap();
    layout
        .split(
            beside(ChartId(0), Direction::TopToBottom, Place::After),
            ChartId(41),
            plain(),
        )
        .unwrap();
    assert_eq!(
        split_ids(&layout),
        [7, 8],
        "above split 7, whatever the chart ids"
    );
    let mut single = ChartLayout::single(ChartId(9), plain());
    assert_eq!(ids(&single), [9], "a single chart has the id it was given");
    single
        .split(
            beside(ChartId(9), Direction::TopToBottom, Place::After),
            ChartId(3),
            plain(),
        )
        .unwrap();
    assert_eq!(
        split_ids(&single),
        [0],
        "a single chart's layout counts splits from 0"
    );
}

/// The ids of `layout`'s splits, outer ones first.
fn split_ids(layout: &ChartLayout) -> Vec<u64> {
    layout
        .dividers(window())
        .into_iter()
        .map(|(divider, _)| divider.split.0)
        .collect::<alloc::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[test]
fn splitting_the_only_chart_makes_a_split() {
    for (place, expected, case) in [
        (Place::After, [0, 1], "after"),
        (Place::Before, [1, 0], "before"),
    ] {
        let mut layout = ChartLayout::single(ChartId(0), plain());
        layout
            .split(
                beside(ChartId(0), Direction::TopToBottom, place),
                ChartId(1),
                plain(),
            )
            .unwrap();
        assert_eq!(ids(&layout), expected, "{case}");
        let LayoutNode::Split(root) = layout.root() else {
            panic!("{case}: the root is a chart");
        };
        assert_eq!(root.id, SplitId(0), "{case}");
        assert_eq!(root.direction, Direction::TopToBottom, "{case}");
        let shares: Vec<f64> = root.children.iter().map(|one| one.share).collect();
        assert_eq!(shares, [1.0, 1.0], "{case}");
    }
}

#[test]
fn a_chart_in_a_split_of_the_same_direction_joins_it() {
    let mut layout = nested();
    layout
        .split(
            beside(ChartId(1), Direction::LeftToRight, Place::Before),
            ChartId(12),
            plain(),
        )
        .unwrap();
    assert_eq!(ids(&layout), [0, 12, 1, 2, 3]);
    let LayoutNode::Split(root) = layout.root() else {
        panic!("the root is a chart");
    };
    let shares: Vec<f64> = root.children.iter().map(|one| one.share).collect();
    assert_eq!(
        shares,
        [1.0, 1.5, 1.5, 4.0],
        "the new chart takes half of chart 1"
    );

    layout
        .split(
            beside(ChartId(3), Direction::TopToBottom, Place::After),
            ChartId(13),
            plain(),
        )
        .unwrap();
    assert_eq!(ids(&layout), [0, 12, 1, 2, 3, 13], "deep in the tree");
    layout
        .split(
            beside(ChartId(0), Direction::TopToBottom, Place::After),
            ChartId(14),
            plain(),
        )
        .unwrap();
    assert_eq!(
        split_ids(&layout),
        [10, 11, 12],
        "no split was made before, so no id was used for one"
    );
}

#[test]
fn a_chart_in_a_split_of_the_other_direction_becomes_a_split() {
    let mut layout = nested();
    layout
        .split(
            beside(ChartId(2), Direction::LeftToRight, Place::After),
            ChartId(12),
            plain(),
        )
        .unwrap();
    let LayoutNode::Split(root) = layout.root() else {
        panic!("the root is a chart");
    };
    let Some(SplitChild {
        share,
        node: LayoutNode::Split(right),
    }) = root.children.get(2)
    else {
        panic!("the right child is a chart");
    };
    assert_eq!(*share, 4.0, "the right column keeps its share");
    let Some(SplitChild {
        share,
        node: LayoutNode::Split(top),
    }) = right.children.first()
    else {
        panic!("chart 2 didn't become a split");
    };
    assert_eq!(*share, 1.0, "the new split keeps chart 2's share");
    assert_eq!(top.id, SplitId(12));
    assert_eq!(top.direction, Direction::LeftToRight);
    assert_eq!(ids(&layout), [0, 1, 2, 12, 3]);
}

#[test]
fn splitting_a_missing_chart_changes_nothing() {
    let mut layout = nested();
    let before = layout.clone();
    for direction in [Direction::LeftToRight, Direction::TopToBottom] {
        assert_eq!(
            layout.split(
                beside(ChartId(9), direction, Place::After),
                ChartId(20),
                plain()
            ),
            Err(ChartLayoutError::NoSuchChart(ChartId(9))),
            "{direction:?}"
        );
    }
    let mut single = ChartLayout::single(ChartId(0), plain());
    assert_eq!(
        single.split(
            beside(ChartId(9), Direction::TopToBottom, Place::After),
            ChartId(20),
            plain()
        ),
        Err(ChartLayoutError::NoSuchChart(ChartId(9))),
        "a single chart"
    );
    assert_eq!(layout, before);
    // Making a split didn't use up an id either.
    layout
        .split(
            beside(ChartId(0), Direction::TopToBottom, Place::After),
            ChartId(20),
            plain(),
        )
        .unwrap();
    assert_eq!(split_ids(&layout), [10, 11, 12]);
}

#[test]
fn a_chart_already_in_the_layout_is_refused() {
    let mut layout = nested();
    let before = layout.clone();
    for (id, case) in [(0, "the chart it goes beside"), (3, "another chart")] {
        assert_eq!(
            layout.split(
                beside(ChartId(0), Direction::TopToBottom, Place::After),
                ChartId(id),
                plain()
            ),
            Err(ChartLayoutError::DuplicateChart(ChartId(id))),
            "{case}"
        );
    }
    assert_eq!(layout, before, "nothing changed");
}

#[test]
fn splitting_needs_a_free_split_id() {
    let mut layout = ChartLayout::new(split(
        u64::MAX - 2,
        Direction::LeftToRight,
        vec![child(1.0, leaf(0)), child(1.0, leaf(1))],
    ))
    .unwrap();
    layout
        .split(
            beside(ChartId(0), Direction::TopToBottom, Place::After),
            ChartId(2),
            plain(),
        )
        .unwrap();
    assert_eq!(
        split_ids(&layout),
        [u64::MAX - 2, u64::MAX - 1],
        "the last split id that fits"
    );
    let before = layout.clone();
    assert_eq!(
        layout.split(
            beside(ChartId(1), Direction::TopToBottom, Place::After),
            ChartId(3),
            plain()
        ),
        Err(ChartLayoutError::OutOfIds),
        "a split needs an id below u64::MAX"
    );
    assert_eq!(layout, before, "nothing changed");
    assert_eq!(
        layout.split(
            beside(ChartId(0), Direction::TopToBottom, Place::After),
            ChartId(3),
            plain()
        ),
        Err(ChartLayoutError::OutOfIds),
        "the check comes first, even where no split would be made"
    );
}

#[test]
fn a_removed_chart_gives_its_share_to_a_neighbour() {
    // (removed, shares of the root's children after, case)
    let cases = [
        (0, vec![4.0, 4.0], "the first gives to the one after"),
        (1, vec![4.0, 4.0], "a middle one gives to the one before"),
    ];
    for (removed, shares, case) in cases {
        let mut layout = nested();
        assert_eq!(layout.remove(ChartId(removed)), Ok(plain()), "{case}");
        let LayoutNode::Split(root) = layout.root() else {
            panic!("{case}: the root is a chart");
        };
        let got: Vec<f64> = root.children.iter().map(|one| one.share).collect();
        assert_eq!(got, shares, "{case}");
    }
}

#[test]
fn a_split_left_with_one_child_gives_way_to_it() {
    let mut layout = nested();
    layout.remove(ChartId(2)).unwrap();
    assert_eq!(
        layout.root(),
        &split(
            10,
            Direction::LeftToRight,
            vec![
                child(1.0, leaf(0)),
                child(3.0, leaf(1)),
                child(4.0, leaf(3))
            ]
        ),
        "chart 3 takes the column's place and share"
    );
    layout.remove(ChartId(0)).unwrap();
    layout.remove(ChartId(1)).unwrap();
    assert_eq!(
        layout.root(),
        &leaf(3),
        "the root split gives way to the last chart"
    );
    assert_eq!(
        layout.remove(ChartId(3)),
        Err(ChartLayoutError::LastChart),
        "the last chart stays"
    );
    assert_eq!(
        layout.remove(ChartId(0)),
        Err(ChartLayoutError::NoSuchChart(ChartId(0))),
        "a removed chart"
    );
    let mut layout = nested();
    let before = layout.clone();
    assert_eq!(
        layout.remove(ChartId(9)),
        Err(ChartLayoutError::NoSuchChart(ChartId(9))),
        "a missing chart"
    );
    assert_eq!(layout, before, "a missing chart changes nothing");
}

#[test]
fn a_removed_chart_s_id_can_come_back() {
    let mut layout = nested();
    layout.remove(ChartId(3)).unwrap();
    layout
        .split(
            beside(ChartId(0), Direction::TopToBottom, Place::After),
            ChartId(3),
            plain(),
        )
        .unwrap();
    assert_eq!(
        ids(&layout),
        [0, 3, 1, 2],
        "the graph may hand the id out again"
    );
}

#[test]
fn areas_divide_the_window_by_share() {
    let areas = nested().areas(window());
    let expected = [
        (ChartId(0), area((0.0, 64.0), (0.0, 256.0))),
        (ChartId(1), area((64.0, 256.0), (0.0, 256.0))),
        (ChartId(2), area((256.0, 512.0), (0.0, 64.0))),
        (ChartId(3), area((256.0, 512.0), (64.0, 256.0))),
    ];
    assert_eq!(areas, expected);
}

#[test]
fn the_last_child_ends_at_the_window_edge() {
    let layout = ChartLayout::new(split(
        9,
        Direction::LeftToRight,
        vec![
            child(1.0, leaf(0)),
            child(1.0, leaf(1)),
            child(1.0, leaf(2)),
        ],
    ))
    .unwrap();
    let window = area((0.0, 0.3), (0.0, 1.0));
    let areas = layout.areas(window);
    let last = areas.last().unwrap().1;
    assert_eq!(last.x.end, 0.3, "no gap from rounding");
    let middle = areas.get(1).unwrap().1;
    assert_eq!(
        middle.x.start,
        areas.first().unwrap().1.x.end,
        "edges shared"
    );
    assert_eq!(last.x.start, middle.x.end, "edges shared");
}

#[test]
fn chart_at_finds_the_chart_under_a_point() {
    let layout = nested();
    let cases = [
        (10.0, 10.0, Some(0), "inside chart 0"),
        (64.0, 10.0, Some(0), "a shared edge belongs to the first"),
        (65.0, 10.0, Some(1), "just past the edge"),
        (
            300.0,
            64.0,
            Some(2),
            "the edge between 2 and 3 belongs to 2",
        ),
        (300.0, 65.0, Some(3), "below it"),
        (512.0, 256.0, Some(3), "the far corner"),
        (513.0, 10.0, None, "right of the window"),
        (10.0, -1.0, None, "above the window"),
        (f64::NAN, 10.0, None, "NaN"),
    ];
    for (x, y, expected, case) in cases {
        assert_eq!(
            layout.chart_at(x, y, window()),
            expected.map(ChartId),
            "{case}"
        );
    }
}

#[test]
fn dividers_lie_on_shared_edges() {
    let dividers = nested().dividers(window());
    let at = |split, after| Divider {
        split: SplitId(split),
        after,
    };
    let expected = [
        (at(10, 0), area((64.0, 64.0), (0.0, 256.0))),
        (at(10, 1), area((256.0, 256.0), (0.0, 256.0))),
        (at(11, 0), area((256.0, 512.0), (64.0, 64.0))),
    ];
    assert_eq!(dividers, expected);
}

#[test]
fn divider_at_finds_the_nearest_within_tolerance() {
    let layout = nested();
    let at = |split, after| {
        Some(Divider {
            split: SplitId(split),
            after,
        })
    };
    let cases = [
        (67.0, 100.0, at(10, 0), "3 pixels right of the first"),
        (68.0, 100.0, None, "past the tolerance"),
        (61.0, 100.0, at(10, 0), "3 pixels left, at the tolerance"),
        (300.0, 66.0, at(11, 0), "the horizontal divider"),
        (
            300.0,
            68.0,
            None,
            "past the tolerance of the horizontal divider",
        ),
        (258.0, 65.0, at(11, 0), "nearer the horizontal one at a T"),
        (257.0, 65.0, at(10, 1), "a tie goes to the outer split"),
        (254.0, 64.0, at(10, 1), "left of the T, the vertical one"),
        (64.0, 257.0, None, "past the end of the line"),
        (f64::NAN, 100.0, None, "NaN"),
    ];
    for (x, y, expected, case) in cases {
        assert_eq!(layout.divider_at(x, y, window(), 3.0), expected, "{case}");
    }
}

#[test]
fn a_dragged_divider_moves_its_two_neighbours() {
    let mut layout = nested();
    let divider = Divider {
        split: SplitId(10),
        after: 1,
    };
    assert_eq!(layout.move_divider(divider, 32.0, window(), 16.0), Ok(true));
    let areas = layout.areas(window());
    assert_eq!(
        areas.first().unwrap().1.x,
        Span::new(0.0, 64.0),
        "chart 0 stays"
    );
    assert_eq!(
        areas.get(1).unwrap().1.x,
        Span::new(64.0, 288.0),
        "chart 1 grows"
    );
    assert_eq!(
        areas.get(2).unwrap().1.x,
        Span::new(288.0, 512.0),
        "the column shrinks"
    );
    let LayoutNode::Split(root) = layout.root() else {
        panic!("the root is a chart");
    };
    let total: f64 = root.children.iter().map(|one| one.share).sum();
    assert_eq!(total, 8.0, "the split keeps its total");
}

#[test]
fn a_divider_stops_at_the_minimum_size() {
    let divider = Divider {
        split: SplitId(10),
        after: 0,
    };
    // Chart 0 is 64 pixels wide and chart 1 192; each keeps 16.
    let cases = [
        (-100.0, 16.0, true, "clamped on the left"),
        (500.0, 240.0, true, "clamped on the right"),
        (-48.0, 16.0, true, "exactly to the minimum"),
        (f64::NAN, 64.0, false, "NaN"),
        (f64::INFINITY, 64.0, false, "infinity"),
        (0.0, 64.0, false, "no move"),
    ];
    for (by, width, moved, case) in cases {
        let mut layout = nested();
        assert_eq!(
            layout.move_divider(divider, by, window(), 16.0),
            Ok(moved),
            "{case}"
        );
        let first = layout.areas(window()).first().unwrap().1;
        assert_eq!(first.x.end, width, "{case}");
    }
    let mut at_minimum = nested();
    at_minimum
        .move_divider(divider, -100.0, window(), 16.0)
        .unwrap();
    assert_eq!(
        at_minimum.move_divider(divider, -5.0, window(), 16.0),
        Ok(false),
        "already at the minimum"
    );
    let mut too_small = nested();
    assert_eq!(
        too_small.move_divider(divider, 5.0, window(), 129.0),
        Ok(false),
        "the pair can't both keep the minimum"
    );
    assert_eq!(too_small, nested(), "nothing moved");
}

#[test]
fn a_vertical_split_moves_along_y() {
    let mut layout = nested();
    let divider = Divider {
        split: SplitId(11),
        after: 0,
    };
    assert_eq!(layout.move_divider(divider, 16.0, window(), 5.0), Ok(true));
    let areas = layout.areas(window());
    assert_eq!(areas.get(2).unwrap().1.y, Span::new(0.0, 80.0));
    assert_eq!(areas.get(3).unwrap().1.y, Span::new(80.0, 256.0));
}

#[test]
fn moving_a_missing_divider_is_an_error() {
    let mut layout = nested();
    let cases = [
        (SplitId(10), 2, "after the last child"),
        (SplitId(11), 1, "after the last child of an inner split"),
        (SplitId(4), 0, "no such split"),
    ];
    for (split, after, case) in cases {
        let divider = Divider { split, after };
        assert_eq!(
            layout.move_divider(divider, 5.0, window(), 1.0),
            Err(ChartLayoutError::NoSuchDivider(divider)),
            "{case}"
        );
    }
    let divider = Divider {
        split: SplitId(10),
        after: 0,
    };
    for size in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(
            layout.move_divider(divider, 5.0, window(), size),
            Err(ChartLayoutError::InvalidSize),
            "minimum size {size}"
        );
    }
    assert_eq!(layout, nested(), "nothing moved");
}

/// Charts 0 and 2 in group 1 and chart 3 in group 2, chart 1 in none.
fn linked_layout() -> ChartLayout {
    let mut layout = nested();
    let links = [(0, Some(1)), (2, Some(1)), (3, Some(2))];
    for (id, link) in links {
        layout.chart_mut(ChartId(id)).unwrap().link = link.map(LinkGroup);
    }
    layout
}

#[test]
fn linked_charts_share_a_group() {
    let layout = linked_layout();
    let linked = |id| -> Vec<u64> { layout.linked(ChartId(id)).iter().map(|one| one.0).collect() };
    assert_eq!(linked(0), [2], "chart 0 follows chart 2");
    assert_eq!(linked(2), [0], "and the other way round");
    assert_eq!(linked(3), Vec::<u64>::new(), "alone in its group");
    assert_eq!(linked(1), Vec::<u64>::new(), "in no group");
    assert_eq!(linked(9), Vec::<u64>::new(), "no such chart");
    assert_eq!(
        layout.charts_in(LinkGroup(1)),
        [ChartId(0), ChartId(2)],
        "group 1"
    );
}

#[test]
fn chart_mut_finds_charts_anywhere() {
    let mut layout = nested();
    for id in [0, 1, 2, 3] {
        layout.chart_mut(ChartId(id)).unwrap().link = Some(LinkGroup(id));
        assert_eq!(
            layout.chart(ChartId(id)).unwrap().link,
            Some(LinkGroup(id)),
            "chart {id}"
        );
    }
    assert!(layout.chart_mut(ChartId(9)).is_none());
    assert!(layout.chart(ChartId(9)).is_none());
}

#[test]
fn errors_read_as_sentences() {
    let cases = [
        (
            ChartLayoutError::LonelySplit(SplitId(3)),
            "split 3 needs at least two children",
        ),
        (
            ChartLayoutError::NoSuchDivider(Divider {
                split: SplitId(3),
                after: 1,
            }),
            "split 3 has no divider after child 1",
        ),
        (
            ChartLayoutError::DuplicateChart(ChartId(4)),
            "two charts have the id 4",
        ),
        (
            ChartLayoutError::LastChart,
            "a window needs at least one chart",
        ),
        (
            ChartLayoutError::TooDeep,
            "a chart can be inside at most 16 splits",
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(alloc::format!("{error}"), expected);
    }
}

#[test]
fn a_window_away_from_the_corner_offsets_every_area() {
    let mut layout = nested();
    let window = area((100.0, 612.0), (50.0, 306.0));
    let areas = layout.areas(window);
    assert_eq!(areas.get(1).unwrap().1, area((164.0, 356.0), (50.0, 306.0)));
    assert_eq!(
        areas.get(3).unwrap().1,
        area((356.0, 612.0), (114.0, 306.0))
    );
    let divider = Divider {
        split: SplitId(10),
        after: 1,
    };
    assert_eq!(layout.move_divider(divider, 32.0, window, 16.0), Ok(true));
    let moved = layout.areas(window);
    assert_eq!(moved.get(1).unwrap().1.x, Span::new(164.0, 388.0));
}

#[test]
fn a_divider_moves_when_the_pair_is_exactly_twice_the_minimum() {
    // Charts 0 and 1 have 256 pixels between them, so each keeps exactly 128.
    let mut layout = nested();
    let divider = Divider {
        split: SplitId(10),
        after: 0,
    };
    assert_eq!(layout.move_divider(divider, 5.0, window(), 128.0), Ok(true));
    assert_eq!(layout.areas(window()).first().unwrap().1.x.end, 128.0);
}

#[test]
fn a_chart_in_the_second_of_two_inner_splits_is_found() {
    let column = |id, first, second| {
        split(
            id,
            Direction::TopToBottom,
            vec![child(1.0, leaf(first)), child(1.0, leaf(second))],
        )
    };
    let mut layout = ChartLayout::new(split(
        9,
        Direction::LeftToRight,
        vec![child(1.0, column(7, 0, 1)), child(1.0, column(8, 2, 3))],
    ))
    .unwrap();
    layout
        .split(
            beside(ChartId(3), Direction::TopToBottom, Place::After),
            ChartId(4),
            plain(),
        )
        .unwrap();
    assert_eq!(ids(&layout), [0, 1, 2, 3, 4]);
    let LayoutNode::Split(root) = layout.root() else {
        panic!("the root is a chart");
    };
    let sizes: Vec<usize> = root
        .children
        .iter()
        .map(|one| match &one.node {
            LayoutNode::Split(inner) => inner.children.len(),
            LayoutNode::Chart { .. } => 1,
        })
        .collect();
    assert_eq!(sizes, [2, 3], "the new chart joined the second column");
}

/// Chart 0 inside `depth` splits that alternate direction, with charts 1 and up beside it.
fn deep(depth: u64) -> LayoutNode {
    (0..depth).fold(leaf(0), |inner, level| {
        let direction = if level % 2 == 0 {
            Direction::LeftToRight
        } else {
            Direction::TopToBottom
        };
        let beside = leaf(level + 1);
        split(
            100 + level,
            direction,
            vec![child(1.0, inner), child(1.0, beside)],
        )
    })
}

#[test]
fn a_layout_nests_at_most_max_depth_splits() {
    let max = u64::try_from(ChartLayout::MAX_DEPTH).unwrap();
    assert_eq!(
        ChartLayout::new(deep(max + 1)),
        Err(ChartLayoutError::TooDeep),
        "new refuses a deeper tree"
    );
    // The innermost split, around chart 0, runs left to right.
    let mut layout = ChartLayout::new(deep(max)).unwrap();
    let before = layout.clone();
    assert_eq!(
        layout.split(
            beside(ChartId(0), Direction::TopToBottom, Place::After),
            ChartId(50),
            plain()
        ),
        Err(ChartLayoutError::TooDeep),
        "a new split would be one too deep"
    );
    assert_eq!(layout, before, "nothing changed");
    assert!(
        layout
            .split(
                beside(ChartId(0), Direction::LeftToRight, Place::After),
                ChartId(50),
                plain()
            )
            .is_ok(),
        "joining the innermost split adds no depth"
    );
}

#[test]
fn a_tiny_minimum_size_never_leaves_a_share_of_zero() {
    let mut layout = ChartLayout::new(two((1.0, leaf(0)), (1e20, leaf(1)))).unwrap();
    let divider = Divider {
        split: SplitId(5),
        after: 0,
    };
    let moved = layout.move_divider(divider, 1e9, window(), 1e-300);
    assert_eq!(moved, Ok(false), "the second share would round to zero");
    let LayoutNode::Split(root) = layout.root() else {
        panic!("the root is a chart");
    };
    assert!(root.children.iter().all(|one| one.share > 0.0));
}

#[test]
fn a_share_too_small_to_halve_is_an_error() {
    let mut layout = ChartLayout::new(two((f64::from_bits(1), leaf(0)), (1.0, leaf(1)))).unwrap();
    let before = layout.clone();
    assert_eq!(
        layout.split(
            beside(ChartId(0), Direction::LeftToRight, Place::After),
            ChartId(50),
            plain()
        ),
        Err(ChartLayoutError::InvalidShare)
    );
    assert_eq!(layout, before, "nothing changed");
}

#[test]
fn a_divider_in_a_window_of_no_width_is_hit_along_y() {
    let layout = ChartLayout::new(split(
        5,
        Direction::TopToBottom,
        vec![child(1.0, leaf(0)), child(1.0, leaf(1))],
    ))
    .unwrap();
    let flat = area((10.0, 10.0), (0.0, 100.0));
    let expected = Divider {
        split: SplitId(5),
        after: 0,
    };
    assert_eq!(
        layout.divider_at(10.0, 51.0, flat, 2.0),
        Some(expected),
        "a pixel below the line"
    );
    assert_eq!(layout.divider_at(10.0, 60.0, flat, 2.0), None, "too far");
}
