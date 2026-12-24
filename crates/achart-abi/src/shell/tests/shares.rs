//! A chart's shares give the pixels the layout draws it on.

use achart_core::ChartId;
use achart_draw::Rect;
use achart_view::{
    Area, Chart, ChartLayout, ChartRange, Direction, LayoutNode, PaneLayout, Span, Split,
    SplitChild, SplitId,
};
use alloc::vec;
use alloc::vec::Vec;

use crate::shell::ChartShares;

/// A split of `children`, each a share and a node, named `id`.
fn split(id: u64, direction: Direction, children: Vec<(f64, LayoutNode)>) -> LayoutNode {
    LayoutNode::Split(Split {
        id: SplitId(id),
        direction,
        children: children
            .into_iter()
            .map(|(share, node)| SplitChild { share, node })
            .collect(),
    })
}

/// A chart named `id`, as a node of a layout.
fn chart(id: u64) -> LayoutNode {
    LayoutNode::Chart {
        id: ChartId(id),
        chart: Chart {
            range: ChartRange::All,
            panes: PaneLayout::default(),
            link: None,
        },
    }
}

/// Layouts of one chart up to seven, some with uneven shares and splits in splits.
fn layouts() -> Vec<ChartLayout> {
    use Direction::{LeftToRight, TopToBottom};
    let equal = |count: u64| (1..=count).map(|id| (1.0, chart(id))).collect::<Vec<_>>();
    let innermost = split(3, LeftToRight, vec![(1.0, chart(3)), (5.0, chart(4))]);
    let inner = vec![(0.7, chart(2)), (0.3, innermost), (0.1, chart(5))];
    let outer = vec![(1.0, chart(1)), (2.0, split(2, TopToBottom, inner))];
    // As dragging a divider leaves them.
    let dragged = vec![(0.337_71, chart(1)), (1.662_29, chart(2))];
    [
        chart(1),
        split(1, LeftToRight, equal(2)),
        split(1, TopToBottom, equal(3)),
        split(1, LeftToRight, equal(7)),
        split(1, LeftToRight, dragged),
        split(1, LeftToRight, outer),
    ]
    .map(|root| ChartLayout::new(root).unwrap())
    .into()
}

/// Areas of many sizes for a shell to show a layout in, on whole pixels and between them.
fn places() -> impl Iterator<Item = Rect> {
    (0_u16..400).map(f32::from).flat_map(|at| {
        let between = Rect {
            x: at * 0.7,
            y: 30.0 + at / 3.0,
            width: 301.0 + at * 7.5,
            height: 203.0 + at * 3.1,
        };
        let whole = Rect {
            x: 0.0,
            y: 30.0,
            width: 640.0 + at,
            height: 480.0 + at,
        };
        [between, whole]
    })
}

/// The device pixels a frontend moves the edges of `area` onto at `scale`. Draw commands carry
/// `f32`s.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a draw command's pixels are f32s, and whole ones fit an i64"
)]
fn device_pixels(area: Area, scale: f32) -> [i64; 4] {
    [area.x.start, area.x.end, area.y.start, area.y.end]
        .map(|edge| (edge as f32 * scale).round() as i64)
}

#[test]
fn shares_give_the_pixels_the_layout_draws_a_chart_on() {
    for (layout, place) in layouts()
        .iter()
        .flat_map(|layout| places().map(move |place| (layout, place)))
    {
        let whole = Area {
            x: Span::new(place.x.into(), (place.x + place.width).into()),
            y: Span::new(place.y.into(), (place.y + place.height).into()),
        };
        let told = ChartShares::of_layout(layout)
            .into_iter()
            .map(|(id, shares)| (id, shares.area_in(place)));
        for ((drawn_id, drawn), (id, told)) in layout.areas(whole).into_iter().zip(told) {
            assert_eq!(id, drawn_id);
            assert_eq!(
                [1.0, 1.25, 1.5, 2.0].map(|scale| device_pixels(told, scale)),
                [1.0, 1.25, 1.5, 2.0].map(|scale| device_pixels(drawn, scale)),
                "{id:?} in {place:?}: {told:?}, drawn on {drawn:?}"
            );
        }
    }
}
