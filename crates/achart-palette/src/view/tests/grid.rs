//! Each row on the grid `icon · title + hint · end · chevron`: the kind's icon, the plugin's
//! name at the end rather than in the title, the chord's keys and the on-dot (#676).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::commands::CommandFlags;
use achart_core::Timestamp;
use achart_ui::{Icon, RowEnd, Rows as _};

use super::{commit, draw_ctx, placement, qctx};
use crate::history::History;
use crate::rows::RowKind;
use crate::rows::{AppCommand, PluginCommand, Sources};
use crate::test_support::{add_plugin, app_cmd, command_with, dark_theme, manifest_with};
use crate::view::Palette;
use crate::view::tree::{build_groups, chord_keys, owner_end};

fn split(id: &str, title: &str, shortcut: Option<&str>) -> PluginCommand {
    PluginCommand {
        plugin_id: String::from("p.workstation"),
        plugin_name: String::from("Workstation"),
        manifest: manifest_with("p.workstation", vec![]),
        bundled: true,
        installed_at: Timestamp(1),
        command: command_with(id, title, CommandFlags::default()),
        shortcut: shortcut.map(String::from),
        toggled_on: None,
    }
}

fn texts(commands: &[achart_draw::Command]) -> Vec<String> {
    let mut out = Vec::new();
    for command in commands {
        match command {
            achart_draw::Command::Text { content, .. } => out.push(content.clone()),
            achart_draw::Command::Clip { commands, .. } => out.extend(texts(commands)),
            achart_draw::Command::FillRects { .. }
            | achart_draw::Command::FillTriangles { .. }
            | achart_draw::Command::StrokeRects { .. }
            | achart_draw::Command::Shadow { .. }
            | achart_draw::Command::Segments { .. }
            | achart_draw::Command::Polyline { .. } => {}
        }
    }
    out
}

#[test]
fn a_plugin_commands_owner_and_keys_sit_at_the_row_end() {
    let plugins = vec![
        split("below", "Split chart below", Some("⌘⇧D")),
        split("right", "Split chart right", None),
    ];
    let sources = Sources {
        plugin_commands: &plugins,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "split", &ctx, &draw));
    let said = texts(&palette.draw(placement(), &draw).commands);
    for expected in ["Split chart below", "Split chart right", "⌘", "⇧", "D"] {
        assert!(
            said.contains(&String::from(expected)),
            "{expected} in {said:?}"
        );
    }
    assert!(
        said.iter().all(|text| !text.contains('—')),
        "no title is joined to its owner: {said:?}"
    );
    let owners = said.iter().filter(|text| *text == "Workstation").count();
    assert_eq!(owners, 1, "the owner shows on the selected row only");

    let groups = build_groups(palette.rows(), palette.scope());
    let parts = groups
        .first()
        .map(|group| group.parts(0))
        .unwrap_or_default();
    assert_eq!(parts.icon, Some(Icon::RUN), "a command's icon");
    assert_eq!(
        parts.end,
        [
            RowEnd::Keys(vec!["⌘".into(), "⇧".into(), "D".into()]),
            RowEnd::Selected("Workstation".into()),
        ]
    );
    assert!(
        parts.hint.is_empty() && parts.chevron,
        "a command opens Keys"
    );
}

#[test]
fn an_app_toggle_that_is_on_shows_its_dot_and_an_add_row_its_chevron() {
    let commands = vec![AppCommand {
        shortcut: Some(String::from("⌥C")),
        toggled_on: Some(true),
        ..app_cmd("crosshair", "Toggle crosshair")
    }];
    let adds = vec![add_plugin(
        "p.cross",
        "Crossover",
        vec![],
        achart_abi::palette::PanePlace::Price,
    )];
    let sources = Sources {
        app_commands: &commands,
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    palette.refresh(&ctx);
    drop(commit(
        &mut palette,
        "cross",
        &ctx,
        &draw_ctx(&dark_theme()),
    ));
    let groups = build_groups(palette.rows(), palette.scope());
    let all: Vec<_> = groups
        .iter()
        .flat_map(|group| {
            (0..group.len()).map(move |i| (group.row(i).into_owned(), group.parts(i)))
        })
        .collect();
    let toggle = all
        .iter()
        .find(|(title, _)| title == "Toggle crosshair")
        .map(|(_, parts)| parts.clone())
        .expect("the toggle's row");
    assert_eq!(
        toggle.end,
        [
            RowEnd::Dot(true),
            RowEnd::Keys(vec!["⌥".into(), "C".into()])
        ],
        "on, then its keys; an app command names no owner"
    );
    let add = all
        .iter()
        .find(|(title, _)| title == "Crossover")
        .map(|(_, parts)| parts.clone())
        .expect("the add row");
    assert_eq!(add.icon, Some(Icon::PANE), "an indicator's icon");
    assert!(add.chevron, "Enter opens its form");
}

#[test]
fn a_chord_splits_into_its_keys() {
    assert_eq!(chord_keys("⌥2"), ["⌥", "2"]);
    assert_eq!(chord_keys("⌘⇧D"), ["⌘", "⇧", "D"]);
    assert_eq!(chord_keys("Ctrl+Shift+P"), ["Ctrl", "Shift", "P"]);
    assert_eq!(chord_keys("Mod K"), ["Mod", "K"]);
    assert_eq!(chord_keys("F5"), ["F5"], "a named key stays whole");
    assert_eq!(chord_keys("+"), ["+"], "a lone plus is the key");
    assert_eq!(
        chord_keys("Ctrl++"),
        ["Ctrl", "+"],
        "a plus after a separator is the key"
    );
    assert_eq!(chord_keys("Ctrl + +"), ["Ctrl", "+"], "with spaces too");
    assert_eq!(chord_keys("⌘+"), ["⌘", "+"], "a glyph chord ending in plus");
    assert_eq!(
        chord_keys("⌃⌥"),
        ["⌃", "⌥"],
        "a chord of only modifiers is one key per modifier"
    );
    assert!(chord_keys("").is_empty(), "an empty chord has no keys");
}

#[test]
fn an_empty_shortcut_adds_no_key_boxes_and_a_trust_row_no_second_name() {
    let commands = vec![AppCommand {
        shortcut: Some(String::from(" ")),
        ..app_cmd("grid", "Grid")
    }];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(commit(&mut palette, "grid", &ctx, &draw_ctx(&dark_theme())));
    let groups = build_groups(palette.rows(), palette.scope());
    let parts = groups
        .first()
        .map(|group| group.parts(0))
        .unwrap_or_default();
    assert!(parts.end.is_empty(), "no key boxes: {:?}", parts.end);
    assert_eq!(
        owner_end(RowKind::Trust, "Polygon"),
        None,
        "a trust row's title is the plugin's name already"
    );
}

#[test]
fn built_rows_read_as_list_rows_with_their_parts() {
    let commands = vec![AppCommand {
        shortcut: Some(String::from("G")),
        ..app_cmd("grid", "Grid")
    }];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let built = crate::rows::build_rows(None, "grid", &qctx(&sources, &history, 100));
    assert_eq!(built.row(0), "Grid", "a row's text is its title alone");
    assert_eq!(
        built.parts(0).end,
        [RowEnd::Keys(vec!["G".into()])],
        "with its parts beside it"
    );
    assert_eq!(built.row(9), "", "a row past the end has no text");
}

#[test]
fn a_rows_value_is_the_last_text_at_its_end() {
    let workspaces = vec![crate::rows::Workspace {
        folder: String::from("/desks/swing"),
        name: String::from("Swing"),
        current: true,
        charts: Some(3),
        saved: None,
    }];
    let sources = Sources {
        workspaces: &workspaces,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let rows = crate::rows::build_rows(None, "swing", &ctx).rows;
    let groups = build_groups(&rows, None);
    let parts = groups
        .first()
        .map(|group| group.parts(0))
        .unwrap_or_default();
    assert_eq!(parts.end, [RowEnd::Text("Current".into())]);
    assert!(parts.hint.is_empty(), "no path");
}

#[test]
fn a_row_an_alias_found_draws_the_alias_as_its_why_badge() {
    let commands = vec![AppCommand {
        command: command_with("layout.two", "Layout: two charts", CommandFlags::default())
            .with_aliases(["split"]),
        shortcut: Some(String::from("⌥2")),
        toggled_on: None,
    }];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(commit(&mut palette, "split", &ctx, &draw));
    let groups = build_groups(palette.rows(), palette.scope());
    let parts = groups
        .first()
        .map(|group| group.parts(0))
        .unwrap_or_default();
    assert_eq!(parts.why, "split", "the badge names the alias");
    let said = texts(&palette.draw(placement(), &draw).commands);
    assert!(said.contains(&String::from("split")), "{said:?}");

    drop(commit(&mut palette, "x", &ctx, &draw));
    let typo = palette
        .rows()
        .iter()
        .find(|row| row.title.starts_with("Layout"));
    assert!(
        typo.is_none_or(|row| row.why.is_none()),
        "no alias, no badge"
    );
}
