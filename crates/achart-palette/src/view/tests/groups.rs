//! The list's order (Best match, the kind groups, then the tail after a line), the footer, and
//! what an empty query shows (#676).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::palette::PanePlace;
use achart_core::Timestamp;
use achart_draw::Command;
use achart_draw::semantic::{Node, Role};
use achart_draw::theme::ColorToken;

use super::{commit, draw_ctx, placement, qctx};
use crate::history::{History, RowId, Sensitivity};
use crate::routing::AskSharing;
use crate::rows::{RowGroup, Sources, build_rows};
use crate::test_support::{add_plugin, app_cmd, ask_provider, dark_theme};
use crate::view::{Palette, PaletteFrame};

/// The texts the frame's semantic tree names, in order. It skips list rows, so a row's title
/// can't stand in for a heading or the footer.
fn texts(node: &Node, out: &mut Vec<String>) {
    if node.role == Role::Text {
        out.push(node.name.clone());
    }
    if node.role != Role::List {
        for child in &node.children {
            texts(child, out);
        }
    }
}

fn said(frame: &PaletteFrame) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(root) = &frame.semantic {
        texts(root, &mut out);
    }
    out
}

/// How many lines the frame draws in `color.divider`, the box's outline aside.
fn dividers(frame: &PaletteFrame) -> usize {
    fn count(commands: &[Command]) -> usize {
        commands
            .iter()
            .map(|command| match command {
                Command::Segments { stroke, segments }
                    if stroke.color == ColorToken::Divider.into() =>
                {
                    segments.len()
                }
                Command::Clip { commands, .. } => count(commands),
                Command::Segments { .. }
                | Command::FillRects { .. }
                | Command::FillTriangles { .. }
                | Command::StrokeRects { .. }
                | Command::Shadow { .. }
                | Command::Polyline { .. }
                | Command::Text { .. } => 0,
            })
            .sum()
    }
    count(&frame.commands)
}

#[test]
fn the_top_ranked_row_heads_the_list_as_best_match() {
    let commands = vec![app_cmd("grid", "Grid"), app_cmd("grid.reset", "Grid reset")];
    let adds = vec![add_plugin("p.grid", "Grid lines", vec![], PanePlace::Price)];
    let sources = Sources {
        app_commands: &commands,
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows(None, "grid", &qctx(&sources, &history, 100));
    let groups: Vec<_> = built.rows.iter().map(|row| row.group.clone()).collect();
    assert_eq!(
        groups,
        [RowGroup::BestMatch, RowGroup::Commands, RowGroup::Add],
        "the top-ranked row leads under Best match, then Commands, then Add"
    );
    assert_eq!(built.default_enter, Some(0), "Enter runs the best match");
    assert_eq!(
        built.rows.first().map(|row| row.title.as_str()),
        Some("Grid"),
        "the best match is the closest title"
    );
}

#[test]
fn the_tail_follows_a_line_after_the_main_groups() {
    let commands = vec![app_cmd("grid", "Grid"), app_cmd("grid.reset", "Grid reset")];
    let asks = vec![ask_provider("p.ask", "Analyst", vec![], AskSharing::Chart)];
    let plain = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let with_ask = Sources {
        app_commands: &commands,
        ask_providers: &asks,
        ..Sources::default()
    };
    let frame = |sources: &Sources<'_>| {
        let (history, theme) = (History::new(), dark_theme());
        let (ctx, draw) = (qctx(sources, &history, 100), draw_ctx(&theme));
        let mut palette = Palette::new();
        palette.open(None, &ctx);
        drop(commit(&mut palette, "grid", &ctx, &draw));
        palette.draw(placement(), &draw)
    };
    let (before, after) = (frame(&plain), frame(&with_ask));
    assert!(
        said(&after).contains(&String::from("Ask")),
        "the Ask group is there"
    );
    assert_eq!(
        dividers(&before),
        2,
        "with no tail: the lines under the head and over the footer"
    );
    assert_eq!(dividers(&after), 3, "and one more, above the tail");
}

#[test]
fn the_footer_says_what_enter_does_and_what_esc_does_next() {
    let commands = vec![app_cmd("grid", "Grid")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(commit(&mut palette, "grid", &ctx, &draw));
    let words = said(&palette.draw(placement(), &draw));
    assert_eq!(
        words.get(words.len().saturating_sub(4)..),
        Some(&["↵ Run", "→ Keys", "Ctrl ↵ Keep open", "Esc Clear"].map(String::from)[..]),
        "a command runs or runs and stays, and Esc clears what was typed: {words:?}"
    );
}

#[test]
fn an_empty_query_lists_recent_rows_and_the_first_run_says_type_to_search() {
    let commands = vec![app_cmd("grid", "Grid")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let open = |history: &History| {
        let ctx = qctx(&sources, history, 100);
        let mut palette = Palette::new();
        palette.open(None, &ctx);
        let frame = palette.draw(placement(), &draw);
        (said(&frame), palette.rows().len())
    };
    let (first_run, rows) = open(&History::new());
    assert!(
        rows == 0 && first_run.contains(&String::from("Type to search")),
        "the first run shows Type to search and no rows: {first_run:?}"
    );
    let mut history = History::new();
    assert!(history.record(
        &RowId::app_command("grid"),
        Sensitivity::Normal,
        Timestamp(50)
    ));
    let (recent, rows) = open(&history);
    assert!(
        rows == 1
            && recent.contains(&String::from("Recent"))
            && !recent.contains(&String::from("Type to search")),
        "after a pick, Recent lists it and Type to search goes: {recent:?}"
    );
    assert!(
        !recent.contains(&String::from("↵ Run")),
        "an empty query has no default row, so Enter does nothing yet"
    );
}

#[test]
fn a_long_list_keeps_the_footer_inside_the_box() {
    let commands: Vec<_> = (0..60)
        .map(|i| app_cmd(&alloc::format!("grid.{i}"), &alloc::format!("Grid {i}")))
        .collect();
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    // Large text makes the head and footer taller than the room reckoned for them.
    let (history, theme) = (History::new(), super::themed_with("size.text-md = 44\n"));
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::with_style(crate::view::PaletteStyle {
        max_height: 300.0,
        ..crate::view::PaletteStyle::default()
    });
    palette.open(None, &ctx);
    drop(commit(&mut palette, "grid", &ctx, &draw));
    let frame = palette.draw(placement(), &draw);
    let footer = frame
        .semantic
        .as_ref()
        .and_then(|root| super::find_label(root, "Esc Clear"))
        .map(|node| node.rect)
        .expect("the footer");
    let bottom = frame.rect.y + frame.rect.height;
    assert!(
        footer.y + footer.height <= bottom && (frame.rect.height - 300.0).abs() < 0.01,
        "the list gives up just the room the footer needs, so it ends inside a full box: {footer:?} in {:?}",
        frame.rect
    );
}

#[test]
fn a_scoped_query_keeps_its_rows_in_one_group() {
    let commands = vec![app_cmd("grid", "Grid"), app_cmd("grid.reset", "Grid reset")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows(
        Some(achart_abi::palette::Scope::Commands),
        "grid",
        &qctx(&sources, &history, 100),
    );
    let groups: Vec<_> = built.rows.iter().map(|row| row.group.clone()).collect();
    assert_eq!(
        groups,
        [RowGroup::Commands, RowGroup::Commands],
        "the scope names the kind, so no Best match splits it"
    );
    assert_eq!(built.default_enter, Some(0), "Enter still runs the top row");
}

#[test]
fn the_footer_names_what_enter_does_for_each_kind() {
    use crate::rows::{PaletteAction, PaletteRow, RowIcon, RowKind, RowOrigin};
    let row = |kind, action| PaletteRow {
        value: None,
        why: None,
        id: RowId::app_command("x"),
        kind,
        icon: RowIcon::Command,
        origin: RowOrigin::App,
        group: RowGroup::Commands,
        title: String::from("X"),
        hint: String::new(),
        shortcut: None,
        toggled_on: None,
        quote: None,
        sensitive: false,
        can_be_default: true,
        action,
    };
    let run = || PaletteAction::RunAppCommand {
        command: String::from("x"),
        arguments: None,
    };
    let verbs: Vec<_> = [
        RowKind::Intent,
        RowKind::Command,
        RowKind::Symbol,
        RowKind::Add,
        RowKind::Setting,
        RowKind::Workspace,
        RowKind::Provider,
        RowKind::ProviderSearch,
        RowKind::ProviderProblem,
        RowKind::Ask,
        RowKind::Trust,
    ]
    .into_iter()
    .map(|kind| crate::view::tree::enter_verb(&row(kind, run())))
    .collect();
    let expected = [
        "Run", "Run", "Open", "Add", "Set", "Open", "Open", "Search", "Retry", "Ask", "Review",
    ]
    .map(Some);
    assert_eq!(verbs, expected);
    assert_eq!(
        crate::view::tree::enter_verb(&row(RowKind::Trust, PaletteAction::NoOp)),
        None,
        "a row Enter does nothing to has no verb"
    );
}
