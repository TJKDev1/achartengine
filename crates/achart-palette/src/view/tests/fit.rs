//! The box fits its rows up to its greatest height, and its head is a search field: a
//! magnifier, a placeholder while the query is empty, and no outline or focus ring (#676).
#![expect(
    clippy::float_cmp,
    reason = "the base theme's lengths and the half-em measurer give whole pixels"
)]

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use achart_draw::theme::{ColorToken, LengthToken};
use achart_draw::{Command, Paint};

use super::{commit, draw_ctx, placement, qctx};
use crate::history::History;
use crate::rows::{AppCommand, Sources};
use crate::test_support::{add_plugin, app_cmd, dark_theme};
use crate::view::{Palette, PaletteFrame};

/// `count` app commands, `Grid 0` to `Grid <count - 1>`.
fn grids(count: usize) -> Vec<AppCommand> {
    (0..count)
        .map(|i| app_cmd(&format!("cmd.grid{i}"), &format!("Grid {i}")))
        .collect()
}

/// The frame the palette draws over `commands` after `query` is typed.
fn frame_for(commands: &[AppCommand], query: &str) -> PaletteFrame {
    let adds = Vec::new();
    frame_with(commands, &adds, query)
}

fn frame_with(
    commands: &[AppCommand],
    adds: &[crate::rows::AddPlugin],
    query: &str,
) -> PaletteFrame {
    let sources = Sources {
        app_commands: commands,
        add_plugins: adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    if !query.is_empty() {
        drop(commit(&mut palette, query, &ctx, &draw));
    }
    palette.draw(placement(), &draw)
}

/// Every command in `commands`, with the ones inside clips, in drawing order.
fn flat(commands: &[Command]) -> Vec<&Command> {
    let mut all = Vec::new();
    for command in commands {
        all.push(command);
        if let Command::Clip { commands, .. } = command {
            all.extend(flat(commands));
        }
    }
    all
}

/// Each text drawn, with its colour.
fn inks(frame: &PaletteFrame) -> Vec<(String, Paint)> {
    flat(&frame.commands)
        .into_iter()
        .filter_map(|command| {
            if let Command::Text { content, color, .. } = command
                && !content.is_empty()
            {
                Some((content.clone(), *color))
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn the_box_grows_a_row_at_a_time_from_its_head() {
    let theme = dark_theme();
    let row = theme.length(LengthToken::PaletteRowHeight);
    let none = frame_for(&grids(3), "").rect.height;
    let two = frame_for(&grids(2), "grid").rect.height;
    let three = frame_for(&grids(3), "grid").rect.height;
    assert!(
        none < two,
        "an empty query shows the head alone: {none} < {two}"
    );
    assert_eq!(three - two, row, "one more row, one row taller");
    let padding = theme.length(LengthToken::MediumSpace);
    let ring = theme.length(LengthToken::FocusWidth);
    let field = frame_for(&grids(3), "")
        .text_area
        .map(|area| area.field)
        .expect("the query field has focus");
    let divider = theme.length(LengthToken::ThinLineWidth);
    assert_eq!(
        none,
        field.height + 2.0 * (padding + ring) + theme.length(LengthToken::SmallSpace) + divider,
        "the empty box is the head, the gap and divider under it, and the padding around them"
    );
}

#[test]
fn one_long_group_shows_its_row_limit_and_many_groups_stop_at_the_greatest_height() {
    let theme = dark_theme();
    let row = theme.length(LengthToken::PaletteRowHeight);
    let eight = frame_for(&grids(8), "grid").rect.height;
    let forty = frame_for(&grids(40), "grid").rect.height;
    assert_eq!(
        forty, eight,
        "a single group lists 8 rows and scrolls the rest"
    );
    let seven = frame_for(&grids(7), "grid").rect.height;
    assert_eq!(eight - seven, row, "up to 8 rows, each row adds its height");

    let adds = |count: usize| -> Vec<_> {
        (0..count)
            .map(|i| {
                add_plugin(
                    &format!("grid.add{i}"),
                    &format!("Grid add {i}"),
                    Vec::new(),
                    achart_abi::palette::PanePlace::New,
                )
            })
            .collect()
    };
    let tall = frame_with(&grids(40), &adds(20), "grid").rect.height;
    let taller = frame_with(&grids(40), &adds(40), "grid").rect.height;
    let style = crate::view::PaletteStyle::default();
    assert!(
        tall == taller && taller <= style.max_height && taller > 10.0 * row,
        "two long groups stop the box growing, more than 10 rows tall, and scroll: {tall}, {taller}"
    );
}

#[test]
fn the_placeholder_shows_only_while_the_query_is_empty() {
    let commands = grids(3);
    let empty = inks(&frame_for(&commands, ""));
    assert_eq!(
        empty,
        [(String::from("Search"), Paint::Token(ColorToken::TextMuted))],
        "the muted placeholder is all the empty box says"
    );
    let typed = inks(&frame_for(&commands, "grid"));
    assert!(
        typed.iter().all(|(content, _)| content != "Search"),
        "typing hides it: {typed:?}"
    );
}

#[test]
fn the_query_field_has_no_outline_or_ring_and_a_magnifier() {
    let frame = frame_for(&grids(2), "grid");
    let field = frame.text_area.map(|area| area.field).expect("focused");
    let strokes: Vec<_> = flat(&frame.commands)
        .into_iter()
        .filter_map(|command| {
            if let Command::StrokeRects { stroke, .. } = command {
                Some(stroke.color)
            } else {
                None
            }
        })
        .collect();
    assert!(
        !strokes.contains(&Paint::Token(ColorToken::Border))
            && !strokes.contains(&Paint::Token(ColorToken::Focus)),
        "no control outline or focus ring: {strokes:?} around {field:?}"
    );
    let magnifier = flat(&frame.commands).into_iter().any(|command| {
        matches!(command, Command::Polyline { stroke, points }
            if stroke.color == Paint::Token(ColorToken::TextMuted) && points.len() == 17)
    });
    assert!(magnifier, "the search field's magnifier");
    assert!(
        matches!(frame.commands.get(1), Some(Command::Polyline { stroke, .. })
            if stroke.color == Paint::Token(ColorToken::Divider)),
        "the box's outline, drawn after its fill, is in color.divider"
    );
}

/// The frame of a palette opened in the Add scope with nothing to add.
fn empty_add_scope() -> PaletteFrame {
    let sources = Sources::default();
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(achart_abi::palette::Scope::Add), &ctx);
    palette.draw(placement(), &draw)
}

#[test]
fn an_empty_scoped_query_with_no_rows_says_no_matches() {
    let said: Vec<_> = inks(&empty_add_scope())
        .into_iter()
        .map(|(text, _)| text)
        .collect();
    assert!(
        said.contains(&String::from("No matches")),
        "a scope with no rows says No matches: {said:?}"
    );
}

#[test]
fn a_scoped_query_field_is_named_by_its_scope() {
    let frame = empty_add_scope();
    let name = frame
        .semantic
        .as_ref()
        .and_then(|root| super::find_role(root, achart_draw::semantic::Role::TextField))
        .map(|node| node.name.clone());
    assert_eq!(
        name.as_deref(),
        Some("Add"),
        "the query field is named for its scope, not its placeholder"
    );
}
