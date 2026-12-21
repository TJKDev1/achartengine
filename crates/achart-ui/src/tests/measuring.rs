//! How often `Ui` measures text: each run once per theme, and nothing for a View or an event
//! over a tree whose text didn't change.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_draw::theme::{LengthToken, MotionToken};

use crate::testing::{Message, Panel, lengths, moved, press};
use crate::{Key, Widget};

/// 100 widgets: 50 rows of a label and a button, each with its own text.
#[expect(
    clippy::ptr_arg,
    reason = "a test panel builds its tree from its state as it is"
)]
fn hundred(labels: &Vec<String>) -> Widget<'_, Message> {
    let rows = labels
        .iter()
        .enumerate()
        .map(|(i, label)| {
            Widget::row(vec![
                Widget::text(label.as_str()),
                Widget::button(Key(i as u64 + 1), format!("Go {i}"), Message::Pressed(1)),
            ])
        })
        .collect();
    Widget::column(rows)
}

fn panel() -> Panel<Vec<String>> {
    let labels = (0..50).map(|i| format!("Label {i}")).collect();
    Panel::new(labels, hundred, |_, _| {})
}

fn calls(panel: &Panel<Vec<String>>) -> usize {
    panel.measure.runs.replace(0)
}

#[test]
fn a_view_measures_each_run_once_and_an_event_over_the_same_text_measures_nothing() {
    let mut panel = panel();
    panel.view();
    // The empty run for the line's height, 50 labels and 50 buttons.
    assert_eq!(calls(&panel), 101, "the first View");
    panel.view();
    assert_eq!(calls(&panel), 0, "a second View");
    panel.input(&moved(5.0, 5.0));
    panel.input(&press(60.0, 5.0));
    assert_eq!(calls(&panel), 0, "pointer events");
}

#[test]
fn new_text_is_measured_and_text_no_longer_drawn_is_forgotten() {
    let mut panel = panel();
    panel.view();
    calls(&panel);
    if let Some(label) = panel.state.first_mut() {
        *label = String::from("Changed");
    }
    panel.view();
    assert_eq!(calls(&panel), 1, "the changed label");
    if let Some(label) = panel.state.first_mut() {
        *label = String::from("Label 0");
    }
    panel.view();
    assert_eq!(
        calls(&panel),
        1,
        "the old label went with the View that didn't draw it"
    );
}

#[test]
fn new_lengths_or_fonts_measure_everything_again() {
    let mut panel = panel();
    panel.view();
    calls(&panel);
    panel.lengths.set_length(LengthToken::TextMd, 13.0);
    panel.view();
    assert_eq!(calls(&panel), 101, "every run at the new size");
    panel.ui.forget_measures();
    panel.view();
    assert_eq!(calls(&panel), 101, "after the panel forgot them");
    panel.lengths.set_length(LengthToken::MediumSpace, 9.0);
    panel.view();
    assert_eq!(
        calls(&panel),
        101,
        "any length can change a size, so any change measures again"
    );
}

#[test]
fn independently_built_tables_invalidate_by_value() {
    let mut panel = panel();
    for (size, duration, expected) in [
        (13.0, 100, 101),
        (13.0, 100, 0),
        (14.0, 100, 101),
        (14.0, 200, 101),
    ] {
        let mut theme = lengths();
        theme.set_length(LengthToken::TextMd, size);
        theme.set_duration(MotionToken::Fast, duration);
        panel.lengths = theme;
        panel.view();
        assert_eq!(calls(&panel), expected, "{size}px, {duration}ms");
    }
}

#[test]
fn a_new_generation_of_the_measurer_measures_everything_again() {
    let mut panel = panel();
    panel.view();
    calls(&panel);
    panel.measure.generation.set(1);
    panel.input(&moved(5.0, 5.0));
    assert_eq!(calls(&panel), 101, "an event lays out with the new fonts");
    panel.view();
    assert_eq!(calls(&panel), 0, "and keeps what it measured");
    panel.measure.generation.set(0);
    panel.view();
    assert_eq!(calls(&panel), 101, "any change, back again too");
}

#[test]
fn a_ui_can_move_to_another_thread() {
    fn send<T: Send>(_: &T) {}
    send(&crate::Ui::new());
}
