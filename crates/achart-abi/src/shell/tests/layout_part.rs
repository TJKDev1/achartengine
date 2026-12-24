//! A chart's part of the layout gives the pixels the layout draws it on.

use achart_core::ChartId;
use achart_draw::Rect;
use achart_view::{
    Area, Chart, ChartLayout, ChartRange, Direction, LayoutNode, PaneLayout, Span, Split,
    SplitChild, SplitId,
};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

use crate::shell::LayoutPart;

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

/// Layouts of one chart up to seven, some uneven and with splits in splits.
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

/// The device pixels a frontend moves the left, right, top and bottom `edges` onto at each scale.
#[expect(clippy::cast_possible_truncation, reason = "whole pixels fit an i64")]
fn device_pixels(edges: [f32; 4]) -> [[i64; 4]; 4] {
    [1.0, 1.25, 1.5, 2.0].map(|scale| edges.map(|edge| (edge * scale).round() as i64))
}

/// The edges of `area` as a draw command carries them.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a draw command's pixels are f32s"
)]
fn edges(area: Area) -> [f32; 4] {
    [area.x.start, area.x.end, area.y.start, area.y.end].map(|edge| edge as f32)
}

#[test]
fn a_part_gives_the_pixels_the_layout_draws_a_chart_on() {
    for (layout, place) in layouts()
        .iter()
        .flat_map(|layout| places().map(move |place| (layout, place)))
    {
        let whole = Area {
            x: Span::new(place.x.into(), (place.x + place.width).into()),
            y: Span::new(place.y.into(), (place.y + place.height).into()),
        };
        let told = LayoutPart::of_layout(layout)
            .into_iter()
            .map(|(id, part)| (id, part.area_in(place), part.rect_in(place)));
        for ((drawn_id, drawn), (id, told, rect)) in layout.areas(whole).into_iter().zip(told) {
            assert_eq!(id, drawn_id);
            let about = format!("{id:?} in {place:?}: {told:?}, drawn on {drawn:?}");
            let pixels = device_pixels(edges(drawn));
            assert_eq!(device_pixels(edges(told)), pixels, "{about}");
            let rect_pixels =
                device_pixels([rect.x, rect.x + rect.width, rect.y, rect.y + rect.height]);
            for ([left, right, top, bottom], drawn) in rect_pixels.into_iter().zip(pixels) {
                assert_eq!([left, top], [drawn[0], drawn[2]], "{about}: {rect:?}");
                let off = [right - drawn[1], bottom - drawn[3]];
                assert!(off.iter().all(|off| off.abs() <= 1), "{about}: {rect:?}");
            }
        }
    }
}

#[test]
fn a_chart_thinner_than_rounding_still_has_its_edges_in_order() {
    let unit = Span::new(0.0, 1.0);
    for direction in [Direction::LeftToRight, Direction::TopToBottom] {
        // The last chart of the middle split has a 1e-16th of it. With these shares the layout's own
        // rounding starts it a step past its end.
        let thin = split(2, direction, vec![(1.0, chart(2)), (1.0e-16, chart(3))]);
        let across = match direction {
            Direction::LeftToRight => Direction::TopToBottom,
            Direction::TopToBottom => Direction::LeftToRight,
        };
        let middle = split(3, across, vec![(1.0, thin), (1.0, chart(4))]);
        let children = vec![(137.0, chart(1)), (370.0, middle), (118.0, chart(5))];
        let layout = ChartLayout::new(split(1, direction, children)).unwrap();
        let areas = layout.areas(Area { x: unit, y: unit });
        assert!(
            areas
                .iter()
                .any(|(_, area)| area.x.start > area.x.end || area.y.start > area.y.end),
            "the case this is about: {areas:?}"
        );
        for (id, part) in LayoutPart::of_layout(&layout) {
            let across = 0.0 <= part.left && part.left <= part.right && part.right <= 1.0;
            let down = 0.0 <= part.top && part.top <= part.bottom && part.bottom <= 1.0;
            assert!(across && down, "{id:?}, {direction:?}: {part:?}");
        }
    }
}
