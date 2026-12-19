//! Tests of what the panel draws over its rows: tags, bold words, ink, filled buttons, dots,
//! links, bands, and a label lined up with the column.

use achart_draw::theme::{ColorToken, LengthToken, Theme, WeightToken};
use achart_draw::{Command, Length, Paint, Point, Rect, Weight};
use achart_ui::{Gap, Widget};
use achart_view::ControlId;

use super::super::tests::Halves;
use super::super::{ButtonKind, Panel, Tree, button_row, row};
use crate::LogicalSize;

const ID: ControlId = ControlId(9);

fn panel(theme: &Theme) -> Panel<'_> {
    Panel::new(theme, &Halves, LogicalSize::new(800, 600), 0.0, None)
}

fn last(panel: &Panel<'_>) -> Vec<Command> {
    panel
        .rows
        .last()
        .map(|row| row.laid.commands.clone())
        .unwrap_or_default()
}

fn text_of(commands: &[Command], word: &str) -> Option<(Point, f32, Weight, Paint)> {
    commands.iter().find_map(|command| match command {
        Command::Text {
            origin,
            content,
            size: Length::Pixels(size),
            weight,
            color,
            ..
        } if content == word => Some((*origin, *size, *weight, *color)),
        Command::Text { .. }
        | Command::FillRects { .. }
        | Command::FillTriangles { .. }
        | Command::Segments { .. }
        | Command::Polyline { .. }
        | Command::StrokeRects { .. }
        | Command::Clip { .. } => None,
    })
}

fn words(words: &[&str]) -> Tree {
    row(
        Gap::Medium,
        words
            .iter()
            .map(|word| Widget::text((*word).to_owned()))
            .collect(),
    )
}

#[test]
fn a_tag_is_outlined_around_its_word() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.custom_row(&words(&["Name", "Required"]), &[]);
    panel.tag_texts(&["Required"]);
    let commands = last(&panel);
    let (origin, size, ..) = text_of(&commands, "Required").unwrap();
    let pad = theme.length(LengthToken::SmallSpace);
    let outlines: Vec<Rect> = commands
        .iter()
        .filter_map(|command| match command {
            Command::StrokeRects { rects, .. } => Some(rects.clone()),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::Text { .. }
            | Command::Clip { .. } => None,
        })
        .flatten()
        .collect();
    // `Halves`: "Required" is 8 half-sizes wide, its ascent 0.75 and its height 1 size.
    assert_eq!(
        outlines,
        [Rect {
            x: origin.x - pad,
            y: origin.y - 0.75 * size - pad / 2.0,
            width: 4.0 * size + 2.0 * pad,
            height: size + pad,
        }],
        "one outline, around Required only"
    );
}

#[test]
fn words_turn_bold_or_take_an_ink() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.custom_row(&words(&["Plain", "Bold"]), &[]);
    panel.strong_text("Bold");
    let commands = last(&panel);
    let strong = Weight::Token(WeightToken::Strong);
    assert_eq!(text_of(&commands, "Bold").unwrap().2, strong, "Bold");
    assert_ne!(
        text_of(&commands, "Plain").unwrap().2,
        strong,
        "Plain stays"
    );
    panel.ink_texts(ColorToken::Background);
    let commands = last(&panel);
    for word in ["Plain", "Bold"] {
        assert_eq!(
            text_of(&commands, word).unwrap().3,
            Paint::Token(ColorToken::Background),
            "{word} in the ink"
        );
    }
}

#[test]
fn a_button_is_filled_and_its_label_drawn_over_the_fill() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    let (tree, ids) = button_row(&[(ID, "Remove", ButtonKind::Secondary)], true);
    panel.custom_row(&tree, &ids);
    let rect = panel.rows.last().unwrap().laid.controls[0].1;
    let before = last(&panel).len();
    panel.fill_button(ID, ColorToken::Danger, ColorToken::OnAccent);
    let commands = last(&panel);
    let added = commands.get(before..).unwrap();
    let [
        Command::FillRects { color, rects },
        Command::Text {
            content,
            color: ink,
            ..
        },
    ] = added
    else {
        panic!("a fill and the label: {added:?}");
    };
    assert_eq!(*color, Paint::Token(ColorToken::Danger), "the fill");
    assert_eq!(rects.as_slice(), [rect], "over the button");
    assert_eq!(content, "Remove", "the label");
    assert_eq!(*ink, Paint::Token(ColorToken::OnAccent), "in the ink");

    let mut disabled = self::panel(&theme);
    let (tree, ids) = button_row(&[(ID, "Remove", ButtonKind::Secondary)], false);
    disabled.custom_row(&tree, &ids);
    let before = last(&disabled);
    disabled.fill_button(ID, ColorToken::Danger, ColorToken::OnAccent);
    assert_eq!(last(&disabled), before, "a disabled button keeps its look");
}

#[test]
fn a_bullet_has_a_dot_beside_its_text() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.bullet("Bars go", ColorToken::Danger);
    let commands = last(&panel);
    let font = theme.length(LengthToken::TextMd);
    let size = (font * 0.4).round();
    let gap = theme.length(LengthToken::SmallSpace) * 2.0;
    let (origin, ..) = text_of(&commands, "Bars go").unwrap();
    let Some(Command::FillRects { color, rects }) = commands.first() else {
        panic!("the dot first: {commands:?}");
    };
    assert_eq!(*color, Paint::Token(ColorToken::Danger), "the dot's colour");
    assert_eq!(
        rects.as_slice(),
        [Rect {
            x: 0.0,
            y: origin.y - font * 0.3 - size / 2.0,
            width: size,
            height: size,
        }],
        "the dot"
    );
    let ring = panel.lengths.length(LengthToken::FocusWidth);
    assert_eq!(
        (origin.x - ring).to_bits(),
        (size + gap - ring).to_bits(),
        "the text after the dot and the gap"
    );
}

#[test]
fn a_link_is_underlined_from_its_start_to_its_end() {
    let theme = Theme::default();
    let panel = panel(&theme);
    let screen = panel.finish(&[(ID, "Restore defaults", ButtonKind::Link)]);
    let (origin, size, ..) = text_of(&screen.commands, "Restore defaults").unwrap();
    let segments: Vec<[Point; 2]> = screen
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::Segments { segments, .. } => Some(segments.clone()),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::StrokeRects { .. }
            | Command::Polyline { .. }
            | Command::Text { .. }
            | Command::Clip { .. } => None,
        })
        .flatten()
        .collect();
    let y = origin.y + size * 0.15;
    assert_eq!(
        segments,
        [[
            Point::new(origin.x, y),
            Point::new(origin.x + 8.0 * size, y)
        ]],
        "one line under the label"
    );
}

#[test]
fn a_band_fills_its_rows_with_a_bar_at_the_left() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.custom_row(&words(&["Before"]), &[]);
    let start = panel.row_count();
    panel.custom_row(&words(&["Inside"]), &[]);
    panel.band(start, Some(ColorToken::Hover), ColorToken::Danger);
    let frame = panel.frame;
    let border = theme.length(LengthToken::ThinLineWidth);
    let pad = theme.length(LengthToken::SmallSpace) / 2.0;
    let row_top = panel.rows[1].top;
    let row_height = panel.rows[1].laid.height;
    let bar = theme.length(LengthToken::SelectedRowMarkWidth);
    let body_top = panel.top;
    let commands = panel.band_commands(body_top, 10_000.0, 0.0);
    let top = body_top + row_top - pad;
    let height = row_height + 2.0 * pad;
    assert_eq!(
        commands,
        [
            Command::FillRects {
                color: Paint::Token(ColorToken::Hover),
                rects: vec![Rect {
                    x: frame.x + border,
                    y: top,
                    width: frame.width - 2.0 * border,
                    height,
                }],
            },
            Command::FillRects {
                color: Paint::Token(ColorToken::Danger),
                rects: vec![Rect {
                    x: frame.x + border,
                    y: top,
                    width: bar,
                    height,
                }],
            },
        ],
        "the fill inside the border, then the bar"
    );
    assert!(
        panel
            .band_commands(body_top, body_top + row_top, 0.0)
            .is_empty(),
        "a band partly out of view isn't drawn"
    );
}

#[test]
fn a_quiet_buttons_label_lines_up_with_the_column() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    let (tree, ids) = button_row(&[(ID, "Kraken", ButtonKind::Quiet)], true);
    panel.custom_row(&tree, &ids);
    let before = panel.rows.last().unwrap().laid.controls[0].1;
    let (label_before, ..) = text_of(&last(&panel), "Kraken").unwrap();
    panel.align_first_label();
    let after = panel.rows.last().unwrap().laid.controls[0].1;
    let (label, ..) = text_of(&last(&panel), "Kraken").unwrap();
    assert_eq!(
        label.x.to_bits(),
        before.x.to_bits(),
        "the label starts where the button started"
    );
    assert_eq!(
        after.x.to_bits(),
        (before.x - (label_before.x - before.x)).to_bits(),
        "the button moves left with it"
    );
}

#[test]
fn only_the_words_ending_the_row_are_tags() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.custom_row(&words(&["Required", "Series", "Required"]), &[]);
    panel.tag_texts(&["Required"]);
    let outlines: Vec<Rect> = last(&panel)
        .iter()
        .filter_map(|command| match command {
            Command::StrokeRects { rects, .. } => Some(rects.clone()),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::Text { .. }
            | Command::Clip { .. } => None,
        })
        .flatten()
        .collect();
    assert_eq!(
        outlines.len(),
        1,
        "the name that reads Required isn't a tag"
    );
    let mut untagged = self::panel(&theme);
    untagged.custom_row(&words(&["Required", "Series"]), &[]);
    let before = last(&untagged);
    untagged.tag_texts(&["Required"]);
    assert_eq!(
        last(&untagged),
        before,
        "a row not ending in its tag draws none"
    );
}

#[test]
fn only_the_first_matching_word_turns_bold() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.custom_row(&words(&["Candles", "Candles"]), &[]);
    panel.strong_text("Candles");
    let strong = Weight::Token(WeightToken::Strong);
    let weights: Vec<bool> = last(&panel)
        .iter()
        .filter_map(|command| match command {
            Command::Text { weight, .. } => Some(*weight == strong),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    assert_eq!(
        weights,
        [true, false],
        "a field reading the name keeps its weight"
    );
}

#[test]
fn a_toast_band_hugs_its_content_without_a_bar() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    let start = panel.row_count();
    panel.custom_row(&words(&["Removed"]), &[]);
    panel.toast_band(start, ColorToken::Text);
    let body_top = panel.top;
    let commands = panel.band_commands(body_top, 10_000.0, 0.0);
    let [Command::FillRects { color, rects }] = commands.as_slice() else {
        panic!("one fill and no bar: {commands:?}");
    };
    assert_eq!(*color, Paint::Token(ColorToken::Text));
    let (origin, size, ..) = text_of(&last(&panel), "Removed").unwrap();
    let margin = panel.padding / 2.0;
    assert_eq!(
        (
            rects[0].x.to_bits(),
            (rects[0].x + rects[0].width).to_bits()
        ),
        (
            (panel.left - margin).to_bits(),
            (panel.left + origin.x + 3.5 * size + margin).to_bits()
        ),
        "from just before the column to just after the word"
    );
}

#[test]
fn a_focused_row_is_laid_out_across_the_column_and_its_focus_ring() {
    // A 3 px ring, since with the default 2 px one `ring + ring` equals `ring * ring`.
    let mut layer = achart_draw::theme::Layer::new("test");
    let focus = achart_draw::theme::Token::Length(LengthToken::FocusWidth);
    layer.set(
        focus,
        achart_draw::theme::Value::parse_for(focus.kind(), "3").unwrap(),
    );
    let theme = Theme::default().with(layer);
    let panel = panel(&theme);
    let ring = panel.lengths.length(LengthToken::FocusWidth);
    let area = panel.focused_row_area();
    assert_eq!(
        area.width.to_bits(),
        (panel.width + 2.0 * ring).to_bits(),
        "the column, with room for the ring on each side"
    );
    assert!(area.focused, "with the keyboard");
}

#[test]
fn a_scrolled_band_moves_up_with_its_rows_and_pads_them() {
    // A 6 px small space gives a 3 px pad, since with the default 4 px one `2 * pad` equals
    // `2 + pad`; and a scroll of 5 tells `- scroll` from `+ scroll`.
    let mut layer = achart_draw::theme::Layer::new("test");
    let small = achart_draw::theme::Token::Length(LengthToken::SmallSpace);
    layer.set(
        small,
        achart_draw::theme::Value::parse_for(small.kind(), "6").unwrap(),
    );
    let theme = Theme::default().with(layer);
    let mut panel = panel(&theme);
    panel.custom_row(&words(&["Before"]), &[]);
    panel.custom_row(&words(&["Before too"]), &[]);
    let start = panel.row_count();
    panel.custom_row(&words(&["Inside"]), &[]);
    panel.band(start, Some(ColorToken::Hover), ColorToken::Danger);
    let row = &panel.rows[2];
    let (row_top, row_height) = (row.top, row.laid.height);
    let body_top = panel.top;
    let scroll = 5.0;
    let commands = panel.band_commands(body_top, 10_000.0, scroll);
    let Some(Command::FillRects { rects, .. }) = commands.first() else {
        panic!("the fill first: {commands:?}");
    };
    let rect = rects[0];
    assert_eq!(
        (rect.y.to_bits(), rect.height.to_bits()),
        (
            (body_top + row_top - scroll - 3.0).to_bits(),
            (row_height + 6.0).to_bits()
        ),
        "the row's place less the scroll, with 3 px above and below"
    );
}

#[test]
fn the_footer_label_sits_on_the_buttons_line() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.footer_label("5 built in");
    let screen = panel.finish(&[(ID, "Restore defaults", ButtonKind::Link)]);
    let (label, ..) = text_of(&screen.commands, "5 built in").unwrap();
    let (button, ..) = text_of(&screen.commands, "Restore defaults").unwrap();
    assert_eq!(
        label.y.to_bits(),
        button.y.to_bits(),
        "the label's baseline is the button's"
    );
}

#[test]
fn a_band_scrolled_partly_above_the_column_isnt_drawn() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.custom_row(&words(&["Before"]), &[]);
    let start = panel.row_count();
    panel.custom_row(&words(&["Inside"]), &[]);
    panel.band(start, Some(ColorToken::Hover), ColorToken::Danger);
    let row_top = panel.rows[1].top;
    let body_top = panel.top;
    assert_eq!(
        panel.band_commands(body_top, 10_000.0, row_top).len(),
        2,
        "scrolled to its row's top, the band is drawn"
    );
    assert!(
        panel
            .band_commands(body_top, 10_000.0, row_top + 1.0)
            .is_empty(),
        "a pixel further, its row's top is out of view, and so is the band"
    );
}

#[test]
fn a_filled_buttons_label_is_only_the_text_inside_it() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    let (buttons, ids) = button_row(&[(ID, "Remove", ButtonKind::Secondary)], true);
    let tree = row(Gap::Medium, vec![Widget::text("Name".to_owned()), buttons]);
    panel.custom_row(&tree, &ids);
    let before = last(&panel).len();
    panel.fill_button(ID, ColorToken::Danger, ColorToken::OnAccent);
    let commands = last(&panel);
    let added: Vec<&str> = commands
        .get(before..)
        .unwrap()
        .iter()
        .filter_map(|command| match command {
            Command::Text { content, .. } => Some(content.as_str()),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    assert_eq!(
        added,
        ["Remove"],
        "Name, beside the button on its line, isn't drawn again"
    );
}

#[test]
fn a_wrapped_bullet_stays_inside_the_column() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    // One-letter words wrap within a letter of the width they get, so a line that took the dot
    // and its gap as room would reach past the column.
    let text = vec!["a"; 400].join(" ");
    panel.bullet(&text, ColorToken::Danger);
    let lines: Vec<(Point, f32, String)> = last(&panel)
        .iter()
        .filter_map(|command| match command {
            Command::Text {
                origin,
                content,
                size: Length::Pixels(size),
                ..
            } => Some((*origin, *size, content.clone())),
            Command::Text { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    assert!(lines.len() > 1, "the text wraps");
    for (origin, size, content) in lines {
        // `Halves`: each letter or space is half the font size wide.
        #[expect(
            clippy::cast_precision_loss,
            reason = "a line has far fewer than 2^24 letters"
        )]
        let end = origin.x + content.chars().count() as f32 * size / 2.0;
        assert!(
            end <= panel.width + 0.01,
            "a line ends at {end}, past the column's {}",
            panel.width
        );
    }
}

#[test]
fn a_band_exactly_at_the_columns_top_is_drawn() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.custom_row(&words(&["Before"]), &[]);
    let start = panel.row_count();
    panel.custom_row(&words(&["Inside"]), &[]);
    panel.band(start, Some(ColorToken::Hover), ColorToken::Danger);
    let (body_top, row_top) = (panel.top, panel.rows[1].top);
    // The scroll that puts the row's top exactly at the edge `band_commands` allows: computed
    // with its own sums, so rounding can't move it past the edge.
    let mut scroll = row_top + super::super::SLACK;
    for _ in 0..8 {
        let edge = body_top + row_top - scroll + super::super::SLACK;
        if edge.to_bits() == body_top.to_bits() {
            break;
        }
        scroll = if edge > body_top {
            scroll.next_up()
        } else {
            scroll.next_down()
        };
    }
    assert_eq!(
        (body_top + row_top - scroll + super::super::SLACK).to_bits(),
        body_top.to_bits(),
        "found the edge"
    );
    assert_eq!(
        panel.band_commands(body_top, 10_000.0, scroll).len(),
        2,
        "a band right at the edge is in view"
    );
    let row_end = body_top + row_top + panel.rows[1].laid.height;
    assert_eq!(
        panel
            .band_commands(body_top, row_end - super::super::SLACK, 0.0)
            .len(),
        2,
        "a band whose end is right at the bottom edge is in view"
    );
}

#[test]
fn a_quiet_button_after_a_word_lines_its_label_up_where_it_started() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    let (buttons, ids) = button_row(&[(ID, "Kraken", ButtonKind::Quiet)], true);
    let tree = row(Gap::Medium, vec![Widget::text("Name".to_owned()), buttons]);
    panel.custom_row(&tree, &ids);
    let before = panel.rows.last().unwrap().laid.controls[0].1;
    let (label_before, ..) = text_of(&last(&panel), "Kraken").unwrap();
    panel.align_first_label();
    let after = panel.rows.last().unwrap().laid.controls[0].1;
    let (label, ..) = text_of(&last(&panel), "Kraken").unwrap();
    assert!(before.x > 0.0, "the button isn't at the row's start");
    assert_eq!(
        label.x.to_bits(),
        before.x.to_bits(),
        "the label moves to where the button was"
    );
    assert_eq!(
        after.x.to_bits(),
        (before.x - (label_before.x - before.x)).to_bits(),
        "the button moves left by the label's inset"
    );
}

#[test]
fn a_bullets_text_wraps_in_the_width_left_after_the_dot() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    let font = theme.length(LengthToken::TextMd);
    let size = (font * 0.4).round();
    let gap = theme.length(LengthToken::SmallSpace) * 2.0;
    let room = panel.width - size - gap;
    // `Halves`: each letter or space is half the font size wide. "a", a space and a word of
    // `letters` need just more than `room`, but no more than the room the dot would leave if
    // its size were added rather than taken away.
    let half = font / 2.0;
    let mut letters = 1_usize;
    while width_of(letters + 2, half) <= room {
        letters += 1;
    }
    assert!(
        width_of(letters + 2, half) <= room + 2.0 * size,
        "the words fit only in the wrong width"
    );
    panel.bullet(&format!("a {}", "b".repeat(letters)), ColorToken::Danger);
    let lines = last(&panel)
        .iter()
        .filter(|command| matches!(command, Command::Text { .. }))
        .count();
    assert_eq!(lines, 2, "the second word wraps to its own line");
}

/// How wide `count` letters are when each is `half` wide.
fn width_of(count: usize, half: f32) -> f32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "a line has far fewer than 2^24 letters"
    )]
    let count = count as f32;
    count * half
}
