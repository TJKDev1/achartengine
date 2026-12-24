//! Tests of the ring's place and of how far a list scrolls to the keyboard's row. The manager's
//! tests move the keyboard.

use achart_draw::theme::{Layer, LengthToken, Theme, Token, Value};
use achart_draw::{Command, Rect};
use achart_view::ControlId;

use super::super::tests::{Halves, bounds};
use super::super::{ButtonKind, Panel, button_row};
use crate::LogicalSize;

const WINDOW: LogicalSize<u32> = LogicalSize {
    width: 800,
    height: 600,
};

#[test]
fn the_ring_is_as_far_from_each_side_as_it_is_wide() {
    let mut layer = Layer::new("a wide ring");
    let width = Token::Length(LengthToken::FocusWidth);
    layer.set(width, Value::parse_for(width.kind(), "3").unwrap());
    let theme = Theme::default().with(layer);
    let mut panel = Panel::card(&theme, &Halves, WINDOW, 0.0, None);
    let id = ControlId(7);
    let place = Rect {
        x: 40.0,
        y: 50.0,
        width: 60.0,
        height: 20.0,
    };
    panel.focus(Some(id), Some(id));
    let Some(Command::Polyline { points, .. }) = panel.ring(&[(id, place)]) else {
        panic!("a ring");
    };
    let around = bounds(points.iter().copied());
    let sides = [
        place.x - around.x,
        place.y - around.y,
        around.x + around.width - place.x - place.width,
        around.y + around.height - place.y - place.height,
    ];
    assert!(
        sides.iter().all(|side| (side - 3.0).abs() < 0.01),
        "{sides:?}"
    );
    assert_eq!(panel.ring(&[(ControlId(8), place)]), None);
}

#[test]
fn a_list_scrolls_no_further_than_the_keyboards_row_needs() {
    let theme = Theme::default();
    let scroll_to = |index: u64, from: f32| {
        let mut panel = Panel::card(&theme, &Halves, WINDOW, from, None);
        for id in 0..10 {
            let (tree, ids) = button_row(&[(ControlId(id), "Remove", ButtonKind::Quiet)], true);
            panel.card_row(None, &tree, &ids);
        }
        panel.focus(Some(ControlId(index)), None);
        let pad = panel.row_pad();
        let rows = panel.rows.iter();
        let edges: Vec<(f32, f32)> = rows
            .map(|row| (row.top - pad, row.top + row.laid.height + pad))
            .collect();
        (panel.focus_scroll(100.0, 1_000.0).unwrap(), edges)
    };
    let (down, edges) = scroll_to(6, 0.0);
    assert!((down - (edges[6].1 - 100.0)).abs() < 0.01, "{down}");
    let (up, _) = scroll_to(3, 300.0);
    assert!((up - edges[3].0).abs() < 0.01, "{up}");
    let (top, _) = scroll_to(0, 300.0);
    assert!(top.abs() < 0.01, "{top}");
}
