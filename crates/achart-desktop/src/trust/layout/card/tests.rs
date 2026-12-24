//! Tests of a card's height, its header and its rows: what it shows can be reached in a window of
//! any size.

use achart_draw::text::{Measure, Run};
use achart_draw::theme::{LengthToken, Theme};
use achart_draw::{Command, Point, Rect};
use achart_ui::Widget;
use achart_view::{ControlId, Shape};

use super::super::tests::{Halves, block, blocks, texts};
use super::super::{ButtonKind, Panel, Screen, Span, Tone, button_row};
use super::MORE_BELOW;
use crate::LogicalSize;

const WINDOW: LogicalSize<u32> = LogicalSize {
    width: 800,
    height: 600,
};

/// A card with eight rows of 40 pixels, scrolled `scroll` pixels down, and no footer unless it
/// needs one.
fn eight_rows(theme: &Theme, scroll: f32) -> Panel<'_> {
    let mut panel = Panel::card(theme, &Halves, WINDOW, scroll, None);
    for _ in 0..8 {
        block(&mut panel, 40.0);
    }
    panel.drop_idle_footer();
    panel
}

#[test]
fn a_held_card_without_room_below_it_says_there_is_more() {
    let theme = Theme::default();
    let held = |scroll| {
        let mut panel = eight_rows(&theme, scroll);
        panel.hold(Some(Span {
            top: 300.0,
            height: 200.0,
        }));
        panel.finish(&[])
    };
    let top = held(0.0);
    assert!((top.frame.top - 300.0).abs() < 1e-4, "it stays there");
    assert!(blocks(&top) < 8);
    let note = achart_chart::testing::leaves(&top.commands)
        .into_iter()
        .find_map(|command| match command {
            Command::Text {
                content, origin, ..
            } => (content == MORE_BELOW).then_some(origin.y),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .expect("the note");
    let bottom = top.frame.top + top.frame.height;
    assert!(note < bottom, "{note} is inside the card, to {bottom}");
    let end = held(top.max_scroll);
    assert!(!texts(&end).contains(&MORE_BELOW), "the last row is there");
}

#[test]
fn a_card_that_just_fits_needs_no_footer() {
    let theme = Theme::default();
    let whole = eight_rows(&theme, 0.0).finish(&[]);
    let in_a_window_with = |room: f32| {
        let mut panel = eight_rows(&theme, 0.0);
        panel.frame.height = room;
        panel.finish(&[])
    };
    let exact = in_a_window_with(whole.frame.height);
    assert_eq!(blocks(&exact), 8, "all of them, with no footer over any");
    assert!(exact.max_scroll < 0.01, "{}", exact.max_scroll);
    let lower = in_a_window_with(whole.frame.height - 1.0);
    assert!(texts(&lower).contains(&MORE_BELOW));
}

/// Whether every control on `screen` is inside its card, which is `width` pixels wide and starts
/// `left` pixels from the window's edge.
fn controls_are_inside(screen: &Screen, left: f32, width: f32) -> bool {
    screen.controls.iter().all(|control| {
        let Shape::Rect(rect) = control.shape else {
            return false;
        };
        rect.x >= left && rect.x + rect.width <= left + width
    })
}

#[test]
fn a_header_too_wide_for_the_card_leaves_nothing_to_click() {
    let theme = Theme::default();
    let (mut whole, mut asked) = (0, 0);
    for width in (40..300).step_by(4) {
        let mut panel = Panel::card(&theme, &Halves, LogicalSize::new(width, 600), 0.0, None);
        let (left, card) = (panel.frame.x, panel.frame.width);
        panel.heading_after_back(
            (ControlId(1), "Back", ButtonKind::Back),
            "Plugins",
            &[(ControlId(2), "Close", ButtonKind::Close)],
        );
        panel.text("a", Tone::Normal);
        let screen = panel.finish(&[]);
        assert!(controls_are_inside(&screen, left, card), "{width}");
        match screen.controls.len() {
            0 => asked += 1,
            2 => whole += 1,
            some => panic!("{width}: {some} of the two buttons"),
        }
    }
    assert!(whole > 0 && asked > 0, "{whole} {asked}");
}

#[test]
fn a_sections_title_takes_the_same_room_with_and_without_a_button() {
    let theme = Theme::default();
    let button = (ControlId(1), "Copy", ButtonKind::Secondary);
    let rows = |button| {
        let mut panel = Panel::card(&theme, &Halves, WINDOW, 0.0, None);
        panel.section_with_button("Log", button);
        block(&mut panel, 10.0);
        let rows = panel.rows.iter().map(|row| (row.top, row.laid.height));
        rows.collect::<Vec<_>>()
    };
    assert_eq!(rows(None), rows(Some(button)));
}

#[test]
fn a_row_fits_only_beside_the_room_for_icons() {
    let theme = Theme::default();
    let mut panel = Panel::card(&theme, &Halves, WINDOW, 0.0, None);
    let fits = |panel: &mut Panel<'_>, chars: usize| {
        let label = "i".repeat(chars);
        let (tree, ids) = button_row(&[(ControlId(1), &label, ButtonKind::Quiet)], true);
        panel.height_if_it_fits(&tree, &ids).is_some()
    };
    let widest = (1..400)
        .take_while(|&chars| fits(&mut panel, chars))
        .last()
        .unwrap();
    panel.make_room_for_icons();
    assert!(!fits(&mut panel, widest), "{widest}");
    assert!(fits(&mut panel, widest / 2));
}

#[test]
fn a_row_with_a_plugins_words_ends_where_other_rows_do() {
    let theme = Theme::default();
    let mut panel = Panel::card(&theme, &Halves, WINDOW, 0.0, None);
    panel.make_room_for_icons();
    let (button, ids) = button_row(&[(ControlId(1), "Remove", ButtonKind::Quiet)], true);
    let tree = Widget::row(vec![Widget::Fill, button]);
    panel.card_row(None, &tree, &ids);
    panel.clipped_card_row(&tree, &ids);
    let [other, plugins] = panel.rows.as_slice() else {
        panic!("two rows: {:?}", panel.rows);
    };
    assert_eq!(plugins.laid.controls.len(), 1);
    assert_eq!(plugins.laid.controls, other.laid.controls);
}

#[test]
fn each_text_a_plugin_wrote_is_clipped_to_its_own_line() {
    let theme = Theme::default();
    let mut panel = Panel::card(&theme, &Halves, WINDOW, 0.0, None);
    let tree = Widget::column(vec![Widget::text("Funding"), Widget::text("By Kite Labs")]);
    let laid = panel.lay(&tree, 400.0, &[]);
    let drawn = laid.commands.clone();
    let clipped = panel.with_texts_clipped(laid).commands;
    let side = theme.length(LengthToken::SmallSpace) / 2.0;
    assert!(side > 0.0);
    let expected: Vec<Command> = drawn
        .into_iter()
        .map(|text| {
            let Command::Text {
                origin,
                content,
                size,
                font,
                weight,
                ..
            } = &text
            else {
                panic!("only texts: {text:?}");
            };
            let line = Halves.measure(&Run {
                content,
                size: theme.pixels(*size),
                font: font.clone(),
                weight: *weight,
            });
            let rect = Rect {
                x: origin.x - side,
                y: origin.y - line.ascent,
                width: line.advance + 2.0 * side,
                height: line.height(),
            };
            Command::Clip {
                offset: Point::new(0.0, 0.0),
                rect,
                commands: vec![text],
            }
        })
        .collect();
    assert_eq!(expected.len(), 2);
    assert_eq!(clipped, expected);
}
