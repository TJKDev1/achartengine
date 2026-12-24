//! Tests of the ring's place and of how far a list scrolls to the keyboard's row. The manager's
//! tests move the keyboard.

use achart_draw::theme::{Layer, LengthToken, Theme, Token, Value};
use achart_draw::{Command, Length, Rect};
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
    panel.ring_around(Some(id));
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
fn a_theme_without_a_ring_still_has_a_thin_one() {
    let width_in = |focus: &str| {
        let mut layer = Layer::new("a ring");
        let width = Token::Length(LengthToken::FocusWidth);
        layer.set(width, Value::parse_for(width.kind(), focus).unwrap());
        let theme = Theme::default().with(layer);
        let mut panel = Panel::card(&theme, &Halves, WINDOW, 0.0, None);
        let id = ControlId(7);
        panel.ring_around(Some(id));
        let place = Rect {
            x: 40.0,
            y: 50.0,
            width: 60.0,
            height: 20.0,
        };
        let Some(Command::Polyline { stroke, .. }) = panel.ring(&[(id, place)]) else {
            panic!("a ring");
        };
        stroke.width
    };
    assert_eq!(width_in("0"), Length::Token(LengthToken::ThinLineWidth));
    assert_eq!(width_in("2"), Length::Token(LengthToken::FocusWidth));
}

#[test]
fn a_list_scrolls_no_further_than_the_keyboards_row_needs() {
    let theme = Theme::default();
    let scroll_to = |index: usize, from: f32| {
        let mut panel = Panel::card(&theme, &Halves, WINDOW, from, None);
        for id in 0..10 {
            let (tree, ids) = button_row(&[(ControlId(id), "Remove", ButtonKind::Quiet)], true);
            panel.card_row(None, &tree, &ids);
        }
        let pad = panel.row_pad();
        let rows = panel.rows.iter();
        let edges: Vec<(f32, f32)> = rows
            .map(|row| (row.top - pad, row.top + row.laid.height + pad))
            .collect();
        (panel.scroll_to(index, 100.0, 1_000.0).unwrap(), edges)
    };
    let (down, edges) = scroll_to(6, 0.0);
    assert!((down - (edges[6].1 - 100.0)).abs() < 0.01, "{down}");
    let (up, _) = scroll_to(3, 300.0);
    assert!((up - edges[3].0).abs() < 0.01, "{up}");
    let (top, _) = scroll_to(0, 300.0);
    assert!(top.abs() < 0.01, "{top}");
}

#[test]
fn a_row_is_shown_whole_where_nothing_else_fits_with_it() {
    let theme = Theme::default();
    let mut panel = Panel::card(&theme, &Halves, WINDOW, 0.0, None);
    panel.section("Built in", None);
    let (tree, ids) = button_row(&[(ControlId(1), "Remove", ButtonKind::Quiet)], true);
    for _ in 0..2 {
        panel.card_row(None, &tree, &ids);
    }
    for index in [1, 2] {
        let row = &panel.rows[index];
        let (top, height) = (row.top, row.laid.height);
        // As tall as the row, and scrolled from above it and from below it.
        for from in [0.0, 500.0] {
            panel.scroll = from;
            let scroll = panel.scroll_to(index, height, 1_000.0).unwrap();
            assert!((scroll - top).abs() < 0.01, "{index}: {scroll} for {top}");
        }
    }
    let far = panel.scroll_to(2, 10.0, 5.0).unwrap();
    assert!(
        (far - 5.0).abs() < 0.01,
        "no further than the column scrolls"
    );
}

#[test]
fn a_column_scrolls_no_further_than_its_question_needs() {
    let theme = Theme::default();
    let mut panel = Panel::card(&theme, &Halves, WINDOW, 0.0, None);
    let (tree, ids) = button_row(&[(ControlId(1), "Remove", ButtonKind::Quiet)], true);
    for index in 0..10 {
        panel.card_row(None, &tree, &ids);
        if index == 6 {
            panel.question(4);
        }
    }
    let (first, last, pad) = (&panel.rows[4], &panel.rows[6], panel.row_pad());
    let (top, end) = (first.top - pad, last.top + last.laid.height + pad);
    let room = end - top + 20.0;
    // From above it, from below it, and in a column that is lower than the question.
    for (from, height, expected) in [
        (0.0, room, end - room),
        (1_000.0, room, top),
        (0.0, 20.0, top),
    ] {
        panel.scroll = from;
        let scroll = panel.question_scroll(height, 1_000.0).unwrap();
        assert!((scroll - expected).abs() < 0.01, "{from}: {scroll}");
    }
    let far = panel.question_scroll(room, 5.0).unwrap();
    assert!(
        (far - 5.0).abs() < 0.01,
        "no further than the column scrolls"
    );
    panel.question = None;
    assert_eq!(panel.question_scroll(room, 5.0), None);
}
