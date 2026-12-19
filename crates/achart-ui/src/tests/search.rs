//! A search field's look and placeholder, and scroll areas and frames that fit their content.
#![expect(
    clippy::float_cmp,
    reason = "the test lengths and the half-em measurer give whole pixels"
)]

use alloc::string::String;
use alloc::vec::Vec;

use achart_draw::input::{NamedKey, TextEvent};
use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Paint, Point};

use super::looks::render;
use super::{flat, outlined, rect, texts};
use crate::testing::{Message, Panel, commit, key, press, three_buttons};
use crate::{FieldLook, Key, Scroll, TextArea, Widget};

const FIELD: Key = Key(1);

/// A panel holding one text field, `look`, with the placeholder `Search`, whose text is the
/// panel's state.
fn field_panel(look: FieldLook, text: &str) -> Panel<String> {
    Panel::new(
        String::from(text),
        move |text: &String| {
            let mut widget = Widget::text_field(FIELD, "Find", text.as_str(), Message::Typed);
            if let Widget::TextField(field) = &mut widget {
                field.placeholder = "Search".into();
                field.look = look;
            }
            widget
        },
        |text, message| {
            if let Message::Typed(new) = message {
                *text = new;
            }
        },
    )
}

/// Each text drawn with its colour and where its baseline starts.
fn inks(commands: &[Command]) -> Vec<(String, Paint, Point)> {
    flat(commands)
        .into_iter()
        .filter_map(|command| {
            if let Command::Text {
                content,
                color,
                origin,
                ..
            } = command
            {
                Some((content.clone(), *color, *origin))
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn the_placeholder_shows_in_the_muted_colour_only_while_the_field_is_empty() {
    let mut panel = field_panel(FieldLook::Search, "");
    let placeholder: Vec<_> = inks(&panel.view().commands)
        .into_iter()
        .filter(|(content, ..)| content == "Search")
        .collect();
    assert_eq!(placeholder.len(), 1, "drawn once");
    assert!(
        placeholder
            .iter()
            .all(|(_, color, _)| *color == Paint::Token(ColorToken::TextMuted)),
        "muted: {placeholder:?}"
    );

    panel.input(&key(NamedKey::Tab));
    panel.text(&TextEvent::Preedit {
        text: "ka".into(),
        cursor: None,
    });
    assert!(
        !texts(&panel.view().commands).contains(&String::from("Search")),
        "text being composed hides it"
    );
    panel.text(&commit("a"));
    assert_eq!(panel.state, "a");
    assert!(
        !texts(&panel.view().commands).contains(&String::from("Search")),
        "typed text hides it"
    );
}

#[test]
fn a_box_field_shows_its_placeholder_too() {
    let mut empty = field_panel(FieldLook::Box, "");
    assert!(
        texts(&empty.view().commands).contains(&String::from("Search")),
        "an empty box field shows the placeholder"
    );
    let mut filled = field_panel(FieldLook::Box, "btc");
    assert!(
        !texts(&filled.view().commands).contains(&String::from("Search")),
        "a filled box field hides it"
    );
}

#[test]
fn a_focused_search_field_draws_a_magnifier_but_no_outline_or_ring() {
    let mut search = field_panel(FieldLook::Search, "btc");
    search.lengths.set_length(LengthToken::FocusWidth, 2.0);
    search.input(&key(NamedKey::Tab));
    assert_eq!(search.ui.focus(), Some(FIELD));
    let commands = search.view().commands;
    assert!(
        outlined(&commands, ColorToken::Border).is_empty(),
        "no outline"
    );
    assert!(outlined(&commands, ColorToken::Focus).is_empty(), "no ring");
    let magnifier: Vec<_> = flat(&commands)
        .into_iter()
        .filter(|command| {
            let muted = Paint::Token(ColorToken::TextMuted);
            matches!(command, Command::Polyline { stroke, points }
                if stroke.color == muted && points.len() == 17)
                || matches!(command, Command::Segments { stroke, segments }
                    if stroke.color == muted && segments.len() == 1)
        })
        .collect();
    assert_eq!(magnifier.len(), 2, "a ring and a handle");

    let mut boxed = field_panel(FieldLook::Box, "btc");
    boxed.lengths.set_length(LengthToken::FocusWidth, 2.0);
    boxed.input(&key(NamedKey::Tab));
    let commands = boxed.view().commands;
    assert_eq!(outlined(&commands, ColorToken::Border).len(), 1, "outline");
    assert_eq!(outlined(&commands, ColorToken::Focus).len(), 1, "ring");
}

/// Where a box field's text starts: its padding.
const BOX_TEXT_START: f32 = 8.0;
/// Where a search field's text starts: the padding, the 12-pixel magnifier and an 8-pixel gap.
const SEARCH_TEXT_START: f32 = 8.0 + 12.0 + 8.0;
/// How wide two characters are with the half-em measurer.
const TWO_CHARACTERS: f32 = 12.0;

#[test]
fn a_search_field_starts_its_text_caret_and_clicks_after_the_magnifier() {
    let mut boxed = field_panel(FieldLook::Box, "abc");
    let mut search = field_panel(FieldLook::Search, "abc");
    let x_of = |panel: &mut Panel<String>, what: &str| {
        inks(&panel.view().commands)
            .into_iter()
            .find(|(content, ..)| content == what)
            .map(|(.., origin)| origin.x)
    };
    assert_eq!(
        x_of(&mut boxed, "abc"),
        Some(BOX_TEXT_START),
        "a box field's text"
    );
    assert_eq!(
        x_of(&mut search, "abc"),
        Some(SEARCH_TEXT_START),
        "a search field's text starts after the magnifier"
    );
    search.state.clear();
    assert_eq!(
        x_of(&mut search, "Search"),
        Some(SEARCH_TEXT_START),
        "and so does its placeholder"
    );
    search.state = "abc".into();

    search.input(&press(SEARCH_TEXT_START + TWO_CHARACTERS + 1.0, 10.0));
    let area: Option<TextArea> = search.view().text_area;
    let caret = area.map(|area| area.caret.x);
    assert_eq!(
        caret,
        Some(SEARCH_TEXT_START + TWO_CHARACTERS),
        "a click two characters in puts the caret after b"
    );
}

/// A scroll area at most `height` high holding three buttons, 76 high together.
fn scroll_panel(height: f32) -> Panel<f32> {
    Panel::new(
        height,
        |height: &f32| {
            Widget::Scroll(Scroll {
                key: Key(9),
                height: *height,
                child: alloc::boxed::Box::new(three_buttons()),
            })
        },
        |_, _| {},
    )
}

#[test]
fn a_scroll_area_is_as_tall_as_short_content_and_at_most_its_height() {
    let mut short = scroll_panel(100.0);
    let frame = short.view();
    assert_eq!(frame.height, 76.0, "the buttons");
    let clip = flat(&frame.commands).into_iter().find_map(|command| {
        if let Command::Clip { rect, .. } = command {
            Some(*rect)
        } else {
            None
        }
    });
    assert_eq!(clip, Some(rect(0.0, 0.0, 300.0, 76.0)), "clipped to them");

    let mut long = scroll_panel(50.0);
    assert_eq!(long.view().height, 50.0, "its height");
}

#[test]
fn a_frame_says_how_tall_its_tree_is() {
    let mut panel = crate::testing::fixed(three_buttons);
    assert_eq!(panel.view().height, 3.0 * 20.0 + 2.0 * 8.0);
    panel.lengths.set_length(LengthToken::FocusWidth, 2.0);
    assert_eq!(
        panel.view().height,
        3.0 * 20.0 + 2.0 * 8.0 + 2.0 * 2.0,
        "and the ring's room above and below"
    );
}

#[test]
fn an_empty_search_field_draws_its_magnifier_and_placeholder_exactly() {
    let mut panel = field_panel(FieldLook::Search, "");
    // The line is 12 high, so the magnifier fills the square from (8, 4) to (20, 16): a ring of
    // radius 3.6 round (13.04, 9.04), and a handle from its lower right to (18.8, 14.8). The
    // placeholder starts at 28 and is clipped 8 short of the field's right edge.
    let expected = "\
line TextMuted/ThinLineWidth 16.64,9.04 16.37,10.42 15.59,11.59 14.42,12.37 13.04,12.64 \
11.66,12.37 10.49,11.59 9.71,10.42 9.44,9.04 9.71,7.66 10.49,6.49 11.66,5.71 13.04,5.44 \
14.42,5.71 15.59,6.49 16.37,7.66 16.64,9.04
lines TextMuted/ThinLineWidth 15.59,11.59-18.8,14.8
clip 24,0 272x20 by 0,0
  text \"\" 28,13 12px Text/Text
clip 28,0 264x20 by 0,0
  text \"Search\" 28,13 12px TextMuted/Text
";
    assert_eq!(render(&panel.view().commands), expected);
}
