//! How styled widgets, bands, toasts and footer labels fit the panel.

use achart_draw::theme::{ColorToken, LengthToken, Theme, ThemeFile, WeightToken};
use achart_draw::{Color, Command, Length, Paint, Point, Rect, Weight};
use achart_ui::{Gap, TextStyle, Widget};
use achart_view::{ControlId, Shape};

use super::super::tests::{Halves, bounds, on_panel};
use super::super::{ButtonKind, Panel, RowLines, SURFACE_STEP, Tree, row};
use crate::LogicalSize;
use crate::trust::mark::TrustMark;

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
    panel.custom_row(
        &row(
            Gap::Medium,
            vec![
                Widget::text("Name"),
                Widget::styled("Required", TextStyle::Tag),
            ],
        ),
        &[],
    );
    let commands = last(&panel);
    let (origin, size, ..) = text_of(&commands, "Required").unwrap();
    let pad = 1.5 * theme.length(LengthToken::SmallSpace);
    let line = theme.length(LengthToken::ThinLineWidth);
    let body = theme.length(LengthToken::TextMd);
    let borders: Vec<&[Point]> = commands
        .iter()
        .filter_map(|command| match command {
            Command::Polyline { points, .. } => Some(points.as_slice()),
            Command::FillRects { .. }
            | Command::FillTriangles { .. }
            | Command::Segments { .. }
            | Command::StrokeRects { .. }
            | Command::Text { .. }
            | Command::Shadow { .. }
            | Command::Clip { .. } => None,
        })
        .collect();
    let [border] = borders.as_slice() else {
        panic!("one border, around Required only: {commands:?}");
    };
    // `Halves`: "Required" is 8 half-sizes wide, and a tag takes the line of body text: its
    // ascent 0.75 and its height 1 body size. The line's middle is half its width inside the
    // tag's edge.
    let inset = line / 2.0;
    let (left, top) = (origin.x - pad, origin.y - 0.75 * body - line);
    let expected = Rect {
        x: left + inset,
        y: top + inset,
        width: 4.0 * size + 2.0 * pad - 2.0 * inset,
        height: body + 2.0 * line - 2.0 * inset,
    };
    assert_bounds(border, expected, "the tag's border");
}

/// Checks that `points` reach each edge of `expected` and no further.
fn assert_bounds(points: &[Point], expected: Rect, what: &str) {
    let bounds = |along: fn(&Point) -> f32| {
        points
            .iter()
            .map(along)
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), at| {
                (low.min(at), high.max(at))
            })
    };
    let ((left, right), (top, bottom)) = (bounds(|p| p.x), bounds(|p| p.y));
    let edges = [
        (left, expected.x),
        (top, expected.y),
        (right, expected.x + expected.width),
        (bottom, expected.y + expected.height),
    ];
    assert!(
        edges
            .iter()
            .all(|(edge, wanted)| (edge - wanted).abs() < 1e-3),
        "{what} is {edges:?}, as (edge, expected) pairs"
    );
}

#[test]
fn a_word_turns_bold() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.custom_row(
        &row(
            Gap::Medium,
            vec![
                Widget::text("Plain"),
                Widget::styled("Bold", TextStyle::Strong),
            ],
        ),
        &[],
    );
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
    let button = |on_press| {
        Widget::Button(achart_ui::Button {
            key: super::super::key_of(1),
            label: "Remove".into(),
            icon: achart_ui::ButtonIcon::None,
            kind: achart_ui::ButtonKind::Danger,
            on_press,
        })
    };
    panel.custom_row(&button(Some(ID)), &[ID]);
    let rect = panel.rows.last().unwrap().laid.controls[0].1;
    let commands = last(&panel);
    let added = commands.as_slice();
    let [
        Command::FillTriangles { color, triangles },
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
    assert_bounds(triangles.as_flattened(), rect, "the fill over the button");
    assert_eq!(content, "Remove", "the label");
    assert_eq!(*ink, Paint::Token(ColorToken::OnAccent), "in the ink");

    let mut disabled = self::panel(&theme);
    disabled.custom_row(&button(None), &[ID]);
    assert_eq!(
        text_of(&last(&disabled), "Remove").unwrap().3,
        Paint::Token(ColorToken::TextMuted),
        "dimmed"
    );
    let fills = last(&disabled)
        .iter()
        .filter(|command| {
            matches!(
                command,
                Command::FillTriangles {
                    color: Paint::Token(ColorToken::DownFill),
                    ..
                }
            )
        })
        .count();
    assert_eq!(fills, 2, "still red, but faint");
}

#[test]
fn a_bullet_has_a_dot_beside_its_text() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    panel.custom_row(
        &Widget::styled("Bars go", TextStyle::Bullet(ColorToken::Danger)),
        &[],
    );
    let commands = last(&panel);
    let font = theme.length(LengthToken::TextMd);
    let size = (font * 0.4).round();
    let gap = theme.length(LengthToken::SmallSpace) * 2.0;
    let (origin, ..) = text_of(&commands, "Bars go").unwrap();
    let Some(Command::FillTriangles { color, triangles }) = commands.first() else {
        panic!("the dot first: {commands:?}");
    };
    assert_eq!(*color, Paint::Token(ColorToken::Danger), "the dot's colour");
    let expected = Rect {
        x: 0.0,
        // Rounded shapes lie on whole pixels.
        y: (origin.y - font * 0.3 - size / 2.0).round(),
        width: size,
        height: size,
    };
    assert_bounds(triangles.as_flattened(), expected, "the dot");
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

/// A screen of `rows` rows of one word each, scrolled `scroll` pixels, with a toast reading
/// "Removed" and a button in the footer.
fn toasted(theme: &Theme, rows: usize, scroll: f32) -> super::super::Screen {
    let mut panel = Panel::card(theme, &Halves, LogicalSize::new(800, 600), scroll, None);
    for _ in 0..rows {
        panel.custom_row(&words(&["Row"]), &[]);
    }
    let undo = Widget::Button(achart_ui::Button {
        key: super::super::key_of(1),
        label: "Undo".into(),
        icon: achart_ui::ButtonIcon::None,
        kind: achart_ui::ButtonKind::StrongQuiet,
        on_press: Some(ID),
    });
    let tree = row(Gap::Medium, vec![Widget::text("Removed".to_owned()), undo]);
    panel.toast(&tree, &[ID], (ColorToken::Text, ColorToken::Background));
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
            Command::FillTriangles {
                color: Paint::Raised(ColorToken::Text, SURFACE_STEP),
                triangles,
            } => Some(bounds(triangles.iter().flatten().copied())),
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
    assert_eq!(ink, on_panel(ColorToken::Background), "in the toast's ink");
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
fn a_wrapped_bullet_stays_inside_the_column() {
    let theme = Theme::default();
    let mut panel = panel(&theme);
    // One-letter words wrap within a letter of the width they get, so a line that took the dot
    // and its gap as room would reach past the column.
    let text = vec!["a"; 400].join(" ");
    panel.custom_row(
        &Widget::styled(text, TextStyle::Bullet(ColorToken::Danger)),
        &[],
    );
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
    panel.custom_row(
        &Widget::styled(
            format!("a {}", "b".repeat(letters)),
            TextStyle::Bullet(ColorToken::Danger),
        ),
        &[],
    );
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
    panel.band(start, Some(ColorToken::Hover.into()), ColorToken::Danger);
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
            (achart_view::Target::Control(id), Shape::Rect(rect)) if id == ID => Some(rect),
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

#[test]
fn a_cards_rows_wrap_when_the_room_beside_an_icon_or_a_bar_is_under_26_text_sizes() {
    let theme = Theme::default();
    // 26 sizes of 12 px, the 20 px beside the column and the 32 px beside the card.
    let least = 26 * 12 + 20 + 32;
    // An icon's 16 px or a block's 3 px bar, each with the space after it.
    let (icon, bar) = (16 + 8, 3 + 8 + 2);
    for (case, room) in [("plain", 0), ("icons", icon), ("block", bar)] {
        let lines = |width| {
            let size = LogicalSize::new(width, 600);
            let mut panel = Panel::card(&theme, &Halves, size, 0.0, None);
            match case {
                "icons" => panel.make_room_for_icons(),
                "block" => panel.start_block(),
                _plain => {}
            }
            panel.row_lines()
        };
        assert_eq!(lines(least + room), RowLines::One, "{case}");
        assert_eq!(lines(least + room - 1), RowLines::Wrapped, "{case}");
    }
}

#[test]
fn a_card_starts_on_a_whole_pixel() {
    let theme = Theme::default();
    let window = |width, height| {
        let panel = Panel::card(&theme, &Halves, LogicalSize::new(width, height), 0.0, None);
        let left = panel.frame.x;
        (left, panel.finish(&[]).frame.top)
    };
    // An eighth of the way down, and in the middle between the margins of 16.
    assert_eq!(window(534, 600), (32.0, 75.0), "even");
    assert_eq!(window(535, 607), (32.0, 75.0), "rounded down");
    assert_eq!(window(536, 608), (33.0, 76.0), "even again");
}

#[test]
fn a_card_is_square_in_a_theme_that_rounds_nothing() {
    let layer = ThemeFile::parse("square", "knob.roundness = 0")
        .unwrap()
        .layer;
    let theme = Theme::default().with(layer);
    let screen = toasted(&theme, 1, 0.0);
    let square = |command: &&Command| {
        matches!(
            command,
            Command::FillRects { .. } | Command::StrokeRects { .. }
        )
    };
    assert_eq!(
        screen
            .commands
            .iter()
            .skip(1)
            .take(2)
            .filter(square)
            .count(),
        2
    );
}

#[test]
fn a_control_lower_than_a_button_is_hit_where_a_card_draws_it() {
    let theme = Theme::default();
    let mut card = Panel::card(&theme, &Halves, LogicalSize::new(534, 600), 0.0, None);
    let tick = Widget::Checkbox(achart_ui::Checkbox {
        key: super::super::key_of(1),
        label: "Ask".into(),
        checked: false,
        look: achart_ui::CheckLook::Box,
        on_toggle: Some(achart_ui::Handler::new(|_| ID)),
    });
    card.custom_row(&tick, &[ID]);
    let (_, hit) = card.rows[0].laid.controls[0];
    // A line of 12 px in a row as tall as a 24 px button.
    assert!((hit.y - 6.0).abs() < 1e-4, "{hit:?}");
    let (label, ..) = text_of(&last(&card), "Ask").unwrap();
    assert!((label.y - hit.y - 9.0).abs() < 1e-4, "{label:?} in {hit:?}");
}

#[test]
fn a_card_shows_its_title_buttons_whole_or_not_at_all() {
    let theme = Theme::default();
    let mark = TrustMark::new("▲", Color::rgb(0x38, 0x82, 0xf6)).unwrap();
    let buttons = [
        (ID, "Install", ButtonKind::Quiet),
        (ControlId(10), "Close", ButtonKind::Close),
    ];
    let mut shown = Vec::new();
    for width in 80..240 {
        let size = LogicalSize::new(width, 600);
        let mut card = Panel::card(&theme, &Halves, size, 0.0, Some(&mark));
        card.heading_with_buttons("Plugins", &buttons);
        // Narrower than the title, so only the title can be too wide.
        card.custom_row(&words(&["a"]), &[]);
        let column = card.left + card.width;
        let screen = card.finish(&[]);
        for control in &screen.controls {
            let Shape::Rect(rect) = control.shape else {
                panic!("a button is a rectangle");
            };
            assert!(
                rect.x + rect.width <= column + 0.01,
                "{width} px wide: {rect:?} ends past {column}"
            );
        }
        shown.push(screen.controls.len());
    }
    assert_eq!(shown.first(), Some(&0), "too narrow for the buttons");
    assert_eq!(shown.last(), Some(&2), "wide enough for both");
}
