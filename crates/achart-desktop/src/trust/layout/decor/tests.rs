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
        | Command::Shadow { .. }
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
            | Command::Shadow { .. }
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
fn a_word_turns_bold() {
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
            | Command::Shadow { .. }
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
            | Command::Shadow { .. }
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
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    assert_eq!(
        weights,
        [true, false],
        "a field reading the name keeps its weight"
    );
}

/// A screen of `rows` rows of one word each, scrolled `scroll` pixels, with a toast reading
/// "Removed" and a button in the footer.
fn toasted(theme: &Theme, rows: usize, scroll: f32) -> super::super::Screen {
    let mut panel = Panel::new(theme, &Halves, LogicalSize::new(800, 600), scroll, None);
    for _ in 0..rows {
        panel.custom_row(&words(&["Row"]), &[]);
    }
    let (undo, ids) = button_row(&[(ID, "Undo", ButtonKind::Quiet)], true);
    let tree = row(Gap::Medium, vec![Widget::text("Removed".to_owned()), undo]);
    panel.toast(
        &tree,
        &ids,
        (ColorToken::Text, ColorToken::Background),
        "Undo",
    );
    panel.finish(&[(ControlId(10), "Close", ButtonKind::Secondary)])
}

#[test]
fn a_toast_stays_above_the_footer_however_far_the_list_scrolls() {
    let theme = Theme::default();
    let top = toasted(&theme, 60, 0.0);
    assert!(top.max_scroll > 0.0, "the list scrolls");
    let bottom = toasted(&theme, 60, top.max_scroll);
    let (at_top, ..) = text_of(&top.commands, "Removed").unwrap();
    let (at_bottom, ..) = text_of(&bottom.commands, "Removed").unwrap();
    assert_eq!(
        at_top, at_bottom,
        "the toast doesn't move as the list scrolls"
    );
    let (close, ..) = text_of(&top.commands, "Close").unwrap();
    assert!(at_top.y < close.y, "it sits above the footer's buttons");
    let rows: Vec<f32> = top
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::Text {
                content, origin, ..
            } if content == "Row" => Some(origin.y),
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
    let last_row = rows.into_iter().fold(f32::MIN, f32::max);
    let toast_fill = top
        .commands
        .iter()
        .find_map(|command| match command {
            Command::FillRects {
                color: Paint::Token(ColorToken::Text),
                rects,
            } => rects.first().copied(),
            Command::Text { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .unwrap();
    assert!(
        last_row < toast_fill.y,
        "the column's rows in view all end above the toast's fill"
    );
    let (_, _, weight, ink) = text_of(&top.commands, "Undo").unwrap();
    assert_eq!(weight, Weight::Token(WeightToken::Strong), "Undo in bold");
    assert_eq!(
        ink,
        Paint::Token(ColorToken::Background),
        "in the toast's ink"
    );
}

#[test]
fn a_toasts_fill_hugs_its_words() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    let tree = words(&["Removed"]);
    panel.toast(
        &tree,
        &[],
        (ColorToken::Text, ColorToken::Background),
        "Removed",
    );
    let at = Point::new(30.0, 200.0);
    let toast = panel.toast.as_ref().unwrap();
    let Command::FillRects { color, rects } = panel.toast_fill(toast, at) else {
        panic!("a fill");
    };
    let (origin, size, ..) = text_of(&toast.laid.commands, "Removed").unwrap();
    let margin = panel.padding / 2.0;
    let pad = theme.length(LengthToken::SmallSpace) / 2.0;
    assert_eq!(color, Paint::Token(ColorToken::Text));
    // `Halves`: "Removed" is 7 half-sizes wide.
    assert_eq!(
        rects,
        [Rect {
            x: at.x - margin,
            y: at.y - pad,
            width: origin.x + 3.5 * size + 2.0 * margin,
            height: toast.laid.height + 2.0 * pad,
        }],
        "from a margin before the column to a margin after the word"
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
            | Command::Shadow { .. }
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
            | Command::Shadow { .. }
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

/// A panel whose second row is a band on `color.hover` with a bar in `color.danger`, in
/// `theme`.
fn banded(theme: &Theme) -> Panel<'_> {
    let mut panel = panel(theme);
    panel.custom_row(&words(&["Before"]), &[]);
    let start = panel.row_count();
    panel.custom_row(&words(&["Inside"]), &[]);
    panel.band(start, Some(ColorToken::Hover), ColorToken::Danger);
    panel
}

/// The clip of each band in `commands`, with what it draws.
fn clips(commands: &[Command]) -> Vec<(Rect, Vec<Command>)> {
    commands
        .iter()
        .filter_map(|command| match command {
            Command::Clip { rect, commands, .. } => Some((*rect, commands.clone())),
            Command::Text { .. }
            | Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::Polyline { .. }
            | Command::StrokeRects { .. }
            | Command::Shadow { .. } => None,
        })
        .collect()
}

#[test]
fn a_band_fills_its_rows_with_a_bar_at_the_left_clipped_to_the_column() {
    let theme = Theme::default();
    let panel = banded(&theme);
    let frame = panel.frame;
    let border = theme.length(LengthToken::ThinLineWidth);
    let pad = theme.length(LengthToken::SmallSpace) / 2.0;
    let (row_top, row_height) = (panel.rows[1].top, panel.rows[1].laid.height);
    let bar = theme.length(LengthToken::SelectedRowMarkWidth);
    let body_top = panel.top;
    let bottom = 500.0;
    let (left, width) = (frame.x + border, frame.width - 2.0 * border);
    let (top, height) = (body_top + row_top - pad, row_height + 2.0 * pad);
    let rect = |x, width| Rect {
        x,
        y: top,
        width,
        height,
    };
    assert_eq!(
        clips(&panel.band_commands(body_top, bottom, 0.0)),
        [(
            Rect {
                x: left,
                y: body_top,
                width,
                height: bottom - body_top,
            },
            vec![
                Command::FillRects {
                    color: Paint::Token(ColorToken::Hover),
                    rects: vec![rect(left, width)],
                },
                Command::FillRects {
                    color: Paint::Token(ColorToken::Danger),
                    rects: vec![rect(left, bar)],
                },
            ],
        )],
        "the fill inside the border, then the bar, clipped to the column"
    );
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
    let panel = banded(&theme);
    let (row_top, row_height) = (panel.rows[1].top, panel.rows[1].laid.height);
    let body_top = panel.top;
    let scroll = 5.0;
    let drawn = clips(&panel.band_commands(body_top, 10_000.0, scroll));
    let Some(Command::FillRects { rects, .. }) = drawn.first().and_then(|(_, inner)| inner.first())
    else {
        panic!("a fill first: {drawn:?}");
    };
    assert_eq!(
        (rects[0].y.to_bits(), rects[0].height.to_bits()),
        (
            (body_top + row_top - scroll - 3.0).to_bits(),
            (row_height + 6.0).to_bits()
        ),
        "the row's place less the scroll, with 3 px above and below"
    );
}

#[test]
fn a_band_partly_in_view_is_drawn_and_one_wholly_out_of_view_isnt() {
    let theme = Theme::default();
    let panel = banded(&theme);
    let pad = theme.length(LengthToken::SmallSpace) / 2.0;
    let (row_top, row_height) = (panel.rows[1].top, panel.rows[1].laid.height);
    let body_top = panel.top;
    let drawn =
        |bottom: f32, scroll: f32| clips(&panel.band_commands(body_top, bottom, scroll)).len();
    assert_eq!(
        drawn(10_000.0, row_top + 1.0),
        1,
        "scrolled partly above the column"
    );
    assert_eq!(
        drawn(body_top + row_top + 1.0, 0.0),
        1,
        "partly below the column"
    );
    // The scroll at which the band's padded end is exactly the column's top, worked out with
    // `band_commands`' own sums so rounding can't move it.
    let mut scroll = row_top + row_height + pad;
    for _ in 0..8 {
        let end = body_top + row_top + row_height - scroll + pad;
        if end.to_bits() == body_top.to_bits() {
            break;
        }
        scroll = if end > body_top {
            scroll.next_up()
        } else {
            scroll.next_down()
        };
    }
    assert_eq!(
        drawn(10_000.0, scroll),
        0,
        "ending right at the column's top"
    );
    assert_eq!(
        drawn(10_000.0, scroll - 0.25),
        1,
        "ending a quarter pixel below it"
    );
    let top = body_top + row_top - pad;
    assert_eq!(drawn(top, 0.0), 0, "starting right at the column's bottom");
    assert_eq!(drawn(top + 0.25, 0.0), 1, "starting just above it");
}

#[test]
fn a_long_footer_label_wraps_before_the_buttons() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    // Long enough to wrap taller than the buttons, so it sits on the footer's bottom.
    panel.footer_label(&vec!["built"; 200].join(" "));
    let screen = panel.finish(&[(ID, "Restore defaults", ButtonKind::Link)]);
    let button = screen
        .controls
        .iter()
        .find_map(|shape| match (shape.target, shape.shape) {
            (achart_view::Target::Control(id), achart_view::Shape::Rect(rect)) if id == ID => {
                Some(rect)
            }
            _other => None,
        })
        .unwrap();
    let lines: Vec<(Point, f32, String)> = screen
        .commands
        .iter()
        .filter_map(|command| match command {
            Command::Text {
                origin,
                content,
                size: Length::Pixels(size),
                ..
            } if content.starts_with("built") => Some((*origin, *size, content.clone())),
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
    assert!(lines.len() > 2, "the label wraps taller than the buttons");
    let lines_y: Vec<f32> = lines.iter().map(|(origin, ..)| origin.y).collect();
    for (origin, size, content) in lines {
        let end = origin.x + width_of(content.chars().count(), size / 2.0);
        assert!(
            end <= button.x,
            "a line of the label ends at {end}, past the button at {}",
            button.x
        );
        assert!(
            origin.y < button.y + button.height,
            "and no line sits below the buttons"
        );
    }
    let last_line = lines_y.into_iter().fold(f32::MIN, f32::max);
    assert!(
        last_line > button.y && last_line < button.y + button.height,
        "its last line is on the buttons' line, at the footer's bottom: {last_line} in {button:?}"
    );
}

/// `content` at `(0, y)` in a laid-out piece `height` tall.
fn laid_text(content: &str, y: f32, height: f32) -> super::super::Laid {
    super::super::Laid {
        commands: vec![Command::Text {
            origin: Point::new(0.0, y),
            content: content.to_owned(),
            size: Length::Pixels(10.0),
            color: Paint::Token(ColorToken::Text),
            font: achart_draw::Font::Token(achart_draw::theme::FontToken::Ui),
            weight: Weight::Token(WeightToken::Text),
        }],
        controls: Vec::new(),
        height,
        overflows: false,
    }
}

#[test]
fn the_footer_places_its_label_by_the_buttons_line_or_on_its_bottom() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    let placed = |panel: &mut Panel<'_>, label_height: f32| {
        let footer = super::super::Footer {
            height: 50.0,
            buttons: laid_text("Button", 0.0, 20.0),
            label: Some(laid_text("Label", 0.0, label_height)),
        };
        let mut drawn = super::super::Drawn {
            commands: Vec::new(),
            controls: Vec::new(),
        };
        panel.place_footer(&mut drawn, &footer, 100.0, false);
        let (label, ..) = text_of(&drawn.commands, "Label").unwrap();
        let (button, ..) = text_of(&drawn.commands, "Button").unwrap();
        (label.y, button.y)
    };
    // The buttons end at the footer's bottom, 100 + 50: they start at 130.
    assert_eq!(
        placed(&mut panel, 8.0),
        (130.0 + (20.0 - 8.0) / 2.0, 130.0),
        "a short label centred on the buttons' 20 px"
    );
    assert_eq!(
        placed(&mut panel, 40.0),
        (100.0 + 50.0 - 40.0, 130.0),
        "a tall one ending at the footer's bottom"
    );
}
