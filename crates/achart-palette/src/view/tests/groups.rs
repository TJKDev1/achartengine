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

/// The texts the frame's semantic tree names, in order, leaving out the rows of lists.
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
        "Best match, then the kind groups"
    );
    assert_eq!(built.default_enter, Some(0), "Enter runs the best match");
    assert_eq!(
        built.rows.first().map(|row| row.title.as_str()),
        Some("Grid")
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
        dividers(&after),
        dividers(&before) + 1,
        "one more line, above the tail"
    );
}

#[test]
fn the_footer_says_what_enter_does_and_that_esc_closes() {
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
    assert!(
        words.contains(&String::from("↵ Run")) && words.contains(&String::from("Esc Close")),
        "a command runs: {words:?}"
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
        "no history: {first_run:?}"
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
        "a pick before: {recent:?}"
    );
    assert!(
        !recent.contains(&String::from("↵ Run")),
        "an empty query has no default row, so Enter does nothing yet"
    );
}
