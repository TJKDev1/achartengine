//! Tests of where the empty state puts its title and Restore button.

use achart_chart::testing::leaves;
use achart_draw::text::Measure as _;
use achart_draw::theme::WeightToken;
use achart_draw::{Command, Point, Rect, Weight};

use super::{Metrics, RESTORE, draw_empty_state, run};
use crate::trust::tests::{Halves, measure};

#[test]
fn the_title_and_button_are_centred_in_the_chart() {
    // With `Halves` each character is half the font size wide and its ascent is three
    // quarters of it, so with a 10 px font: "Nothing to draw" is 75 wide, the detail "ABCD" 20,
    // "Restore" 35, a line 12.5 high; the button is 35 + 4 * 3 = 47 by 12.5 + 2 * 3 = 18.5, and
    // the block 2 * 12.5 + 4 + 18.5 = 47.5 high, starting at 50 + (100 - 47.5) / 2 = 76.25. A
    // padding of 3 rather than 2 tells `2 * padding` from `2 + padding`.
    let metrics = Metrics {
        font_size: 10.0,
        padding: 3.0,
        gap: 4.0,
    };
    let area = Rect {
        x: 100.0,
        y: 50.0,
        width: 200.0,
        height: 100.0,
    };
    let mut commands = Vec::new();
    let button = draw_empty_state(area, "ABCD", metrics, &Halves, &mut commands);
    assert_eq!(
        button,
        Rect {
            x: 176.5,
            y: 105.25,
            width: 47.0,
            height: 18.5,
        },
        "the button"
    );
    let [Command::Clip { rect, commands, .. }] = commands.as_slice() else {
        panic!("one clip: {commands:?}");
    };
    assert_eq!(*rect, area, "clipped to the chart");
    let texts: Vec<(&str, Point)> = commands
        .iter()
        .filter_map(|command| match command {
            Command::Text {
                content, origin, ..
            } => Some((content.as_str(), *origin)),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    assert_eq!(
        texts,
        [
            ("Nothing to draw", Point::new(162.5, 83.75)),
            ("ABCD", Point::new(190.0, 96.25)),
            ("Restore", Point::new(182.5, 115.75)),
        ],
        "the heading, the detail and the button's label"
    );
}

#[test]
fn restore_is_drawn_and_measured_as_a_primary_buttons_label() {
    let metrics = Metrics {
        font_size: 10.0,
        padding: 3.0,
        gap: 4.0,
    };
    let area = Rect {
        x: 0.0,
        y: 0.0,
        width: 200.0,
        height: 100.0,
    };
    let mut commands = Vec::new();
    // The real font, because it is wider at a heavier weight.
    let button = draw_empty_state(area, "", metrics, measure(), &mut commands);
    let label = measure().measure(&run(RESTORE, 10.0, WeightToken::Label));
    assert_eq!(
        button.width.to_bits(),
        (label.advance + 4.0 * 3.0).to_bits()
    );
    let weights: Vec<Weight> = leaves(&commands)
        .into_iter()
        .filter_map(|command| match command {
            Command::Text {
                content, weight, ..
            } if content == RESTORE => Some(*weight),
            Command::Text { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    assert_eq!(weights, [Weight::Token(WeightToken::Label)]);
}

#[test]
fn a_chart_too_short_for_the_state_starts_it_at_its_top() {
    let metrics = Metrics {
        font_size: 10.0,
        padding: 2.0,
        gap: 4.0,
    };
    let area = Rect {
        x: 0.0,
        y: 10.0,
        width: 100.0,
        height: 20.0,
    };
    let button = draw_empty_state(area, "A", metrics, &Halves, &mut Vec::new());
    assert_eq!(
        button.y.to_bits(),
        (10.0_f32 + 2.0 * 12.5 + 4.0).to_bits(),
        "the block starts at the chart's top"
    );
}
