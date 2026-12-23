//! The footer's keys and what they do: Esc clears, goes back or closes, `?` lists the scopes,
//! → opens a row's inputs and Mod+Enter runs a row and stays open (#681).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::commands::CommandFlags;
use achart_abi::palette::{PanePlace, Scope};
use achart_abi::settings_schema::SettingsSchema;
use achart_draw::input::{Input, Key as KeyName, KeyEvent, KeyState, Modifiers, NamedKey};
use achart_draw::semantic::{Node, Role};

use super::{commit, draw_ctx, named_key, placement, qctx};
use crate::history::History;
use crate::rows::{AppCommand, PaletteAction, RowKind, Sources};
use crate::test_support::{add_plugin, app_cmd, command_with, dark_theme};
use crate::view::{Palette, PaletteEffect, PaletteLevel, PrimaryKey, QUERY_FIELD};

/// The texts under `node`, starting again after each list.
fn walk(node: &Node, out: &mut Vec<String>) {
    if node.role == Role::List {
        out.clear();
        return;
    }
    if node.role == Role::Text {
        out.push(node.name.clone());
    }
    for child in &node.children {
        walk(child, out);
    }
}

/// The footer's words: the texts after the last list, which end with the footer row.
fn footer(palette: &mut Palette) -> Vec<String> {
    let theme = dark_theme();
    let frame = palette.draw(placement(), &draw_ctx(&theme));
    let mut texts = Vec::new();
    if let Some(root) = &frame.semantic {
        walk(root, &mut texts);
    }
    texts
}

fn enter_with(modifiers: Modifiers) -> Input {
    Input::Key(KeyEvent {
        key: KeyName::Named(NamedKey::Enter),
        unmodified: KeyName::Named(NamedKey::Enter),
        state: KeyState::Pressed,
        modifiers,
    })
}

const CONTROL: Modifiers = Modifiers {
    control: true,
    ..Modifiers::NONE
};
const META: Modifiers = Modifiers {
    meta: true,
    ..Modifiers::NONE
};

/// An Add with no inputs, which Enter adds at once.
fn plain_add() -> crate::rows::AddPlugin {
    crate::rows::AddPlugin {
        schema: SettingsSchema::default(),
        ..add_plugin("p.volume", "Volume", vec![], PanePlace::New)
    }
}

#[test]
fn esc_clears_the_query_then_drops_the_scope_then_closes() {
    let commands = vec![app_cmd("grid", "Grid")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let mut palette = Palette::new();
    palette.open(Some(Scope::Commands), &ctx);
    drop(commit(&mut palette, "grid", &ctx, &draw));
    assert_eq!(
        footer(&mut palette).last().map(String::as_str),
        Some("Esc Clear")
    );

    let cleared = palette.input(&named_key(NamedKey::Escape), &ctx, &draw);
    assert_eq!(
        cleared.effects,
        [PaletteEffect::QueryChanged {
            scope: Some(Scope::Commands),
            query: String::new(),
        }],
        "the hosts' catalogs hear the empty query"
    );
    assert!(palette.is_open() && palette.query().is_empty());
    assert_eq!(palette.scope(), Some(Scope::Commands), "the scope stays");
    assert_eq!(
        footer(&mut palette).last().map(String::as_str),
        Some("Esc Back")
    );

    let back = palette.input(&named_key(NamedKey::Escape), &ctx, &draw);
    assert!(back.used && palette.is_open() && palette.scope().is_none());
    assert_eq!(
        footer(&mut palette).last().map(String::as_str),
        Some("Esc Close")
    );

    let closed = palette.input(&named_key(NamedKey::Escape), &ctx, &draw);
    assert!(!palette.is_open() && closed.effects.contains(&PaletteEffect::Close));
}

#[test]
fn help_shows_on_an_empty_unscoped_query_and_question_mark_lists_the_scopes() {
    let commands = vec![app_cmd("grid", "Grid")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    assert_eq!(
        footer(&mut palette),
        ["Type to search", "? Help", "Esc Close"],
        "the first-run box offers Help"
    );

    drop(commit(&mut palette, "?", &ctx, &draw));
    let scopes: Vec<(RowKind, &str, Option<&str>)> = palette
        .rows()
        .iter()
        .map(|row| (row.kind, row.title.as_str(), row.shortcut.as_deref()))
        .collect();
    assert_eq!(
        scopes,
        [
            (RowKind::Scope, "Commands", Some(">")),
            (RowKind::Scope, "Symbols", Some("@")),
            (RowKind::Scope, "Add", Some("+")),
            (RowKind::Scope, "Settings", Some("#")),
            (RowKind::Scope, "Workspaces", Some("~")),
            (RowKind::Scope, "Ask", Some("!")),
        ],
        "one row a scope, its prefix as its key"
    );
    assert_eq!(palette.selected_row(), None, "none is the default");
    assert!(
        !footer(&mut palette).contains(&String::from("? Help")),
        "Help goes once something is typed"
    );

    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    assert_eq!(
        footer(&mut palette).first().map(String::as_str),
        Some("↵ Use")
    );
    let used = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert_eq!(
        used.effects,
        [PaletteEffect::QueryChanged {
            scope: Some(Scope::Symbols),
            query: String::new(),
        }],
        "the palette takes the scope itself and hands the host no action"
    );
    assert!(palette.is_open() && palette.query().is_empty());
    assert_eq!(palette.scope(), Some(Scope::Symbols));
}

#[test]
fn help_lists_the_scopes_after_what_matched_and_not_inside_a_scope() {
    let commands = vec![app_cmd("help.docs", "Help")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(commit(&mut palette, "HELP", &ctx, &draw));
    let kinds: Vec<RowKind> = palette.rows().iter().map(|row| row.kind).collect();
    assert_eq!(
        kinds,
        [
            RowKind::Command,
            RowKind::Scope,
            RowKind::Scope,
            RowKind::Scope,
            RowKind::Scope,
            RowKind::Scope,
            RowKind::Scope,
        ],
        "the Help command first, then the scopes"
    );
    assert_eq!(
        palette.selected_row().map(|row| row.title.as_str()),
        Some("Help"),
        "Enter still runs the command help names"
    );
    let mut scoped = Palette::new();
    scoped.open(Some(Scope::Commands), &ctx);
    drop(commit(&mut scoped, "help", &ctx, &draw));
    assert!(
        scoped.rows().iter().all(|row| row.kind != RowKind::Scope),
        "in a scope, help is only a word to search"
    );
}

#[test]
fn right_arrow_at_the_end_of_the_query_opens_an_adds_inputs() {
    let adds = vec![plain_add()];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let open = || {
        let mut palette = Palette::new();
        palette.open(None, &ctx);
        drop(commit(&mut palette, "volume", &ctx, &draw));
        palette
    };
    let mut palette = open();
    assert!(matches!(
        palette.selected_row().map(|row| &row.action),
        Some(PaletteAction::AddPlugin { .. })
    ));
    assert_eq!(
        footer(&mut palette),
        ["↵ Add", "→ Inputs", "Ctrl ↵ Keep open", "Esc Clear"],
        "three hints for the row, then Esc"
    );
    let drilled = palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw);
    assert!(drilled.used);
    assert!(
        matches!(palette.level(), PaletteLevel::Form { .. }),
        "→ opens the Add's form, where Enter would add it at once"
    );

    let mut moved = open();
    drop(moved.input(&named_key(NamedKey::ArrowLeft), &ctx, &draw));
    drop(moved.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
    assert!(
        matches!(moved.level(), PaletteLevel::Search),
        "with the caret inside the query, → moves the caret"
    );
    assert_eq!(moved.ui.caret(QUERY_FIELD), Some("volume".len()));
}

#[test]
fn right_arrow_opens_keys_and_run_preserves_the_command() {
    let commands = vec![app_cmd("grid", "Grid")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(commit(&mut palette, "grid", &ctx, &draw));
    assert!(footer(&mut palette).contains(&String::from("→ Keys")));
    let pressed = palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw);
    assert!(pressed.effects.is_empty() && matches!(palette.level(), PaletteLevel::Command(_)));
    assert_eq!(palette.selected_row().unwrap().title, "Keys");
    drop(palette.input(&named_key(NamedKey::Enter), &ctx, &draw));
    assert!(footer(&mut palette).contains(&String::from("⌫ Remove")));
    drop(palette.input(&named_key(NamedKey::Escape), &ctx, &draw));
    assert!(!palette.capturing_keys());
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    let run = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert_eq!(
        run.effects,
        [
            PaletteEffect::Activate(PaletteAction::RunAppCommand {
                command: "grid".into(),
                arguments: None
            }),
            PaletteEffect::Close
        ]
    );
}

#[test]
fn mod_enter_runs_the_row_and_keeps_the_box_open_with_the_query_cleared() {
    let commands = vec![app_cmd("grid", "Grid")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let mut palette = Palette::new();
    palette.set_primary_key(PrimaryKey::Command);
    palette.open(None, &ctx);
    drop(commit(&mut palette, "grid", &ctx, &draw));
    assert!(footer(&mut palette).contains(&String::from("⌘ ↵ Keep open")));

    let kept = palette.input(&enter_with(META), &ctx, &draw);
    assert_eq!(
        kept.effects,
        [
            PaletteEffect::Activate(PaletteAction::RunAppCommand {
                command: String::from("grid"),
                arguments: None,
            }),
            PaletteEffect::QueryChanged {
                scope: None,
                query: String::new(),
            },
        ]
    );
    assert!(palette.is_open() && palette.query().is_empty());
    let again = palette.input(&enter_with(META), &ctx, &draw);
    assert!(
        !again
            .effects
            .iter()
            .any(|e| matches!(e, PaletteEffect::Activate(_))),
        "a second press runs nothing: the empty query has no default row"
    );

    // Control isn't the primary key on macOS: Ctrl+Enter is Enter, which closes.
    drop(commit(&mut palette, "grid", &ctx, &draw));
    let entered = palette.input(&enter_with(CONTROL), &ctx, &draw);
    assert!(entered.effects.contains(&PaletteEffect::Close) && !palette.is_open());
}

#[test]
fn mod_enter_on_a_row_that_cant_stay_open_runs_it_as_enter_does() {
    let sensitive = CommandFlags {
        sensitive: true,
        ..CommandFlags::default()
    };
    let commands = vec![AppCommand {
        command: command_with("order.send", "Send order", sensitive),
        shortcut: None,
        toggled_on: None,
    }];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(commit(&mut palette, "send order", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    let pressed = palette.input(&enter_with(CONTROL), &ctx, &draw);
    assert!(
        pressed.effects.contains(&PaletteEffect::Close) && !palette.is_open(),
        "a sensitive command never stays open: {:?}",
        pressed.effects
    );
}

#[test]
fn mod_enter_with_another_modifier_or_while_catalogs_load_is_enter() {
    let commands = vec![app_cmd("grid", "Grid")];
    let sources = Sources {
        app_commands: &commands,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let open = || {
        let mut palette = Palette::new();
        palette.open(None, &ctx);
        drop(commit(&mut palette, "grid", &ctx, &draw));
        palette
    };
    let mut shifted = open();
    let control_shift = Modifiers {
        shift: true,
        ..CONTROL
    };
    let pressed = shifted.input(&enter_with(control_shift), &ctx, &draw);
    assert!(
        pressed.effects.contains(&PaletteEffect::Close),
        "Ctrl+Shift+Enter isn't Mod+Enter"
    );

    let mut loading = open();
    loading.set_pending_catalogs([String::from("p.source")]);
    let pressed = loading.input(&enter_with(CONTROL), &ctx, &draw);
    assert!(
        pressed.effects.is_empty() && loading.is_waiting_for_catalogs(),
        "the default may still change, so it waits as Enter does"
    );
}

#[test]
fn the_primary_key_counts_only_alone() {
    let with = |control, meta, shift, alt| Modifiers {
        control,
        meta,
        shift,
        alt,
    };
    let cases = [
        (with(true, false, false, false), true, false),
        (with(false, true, false, false), false, true),
        (with(true, true, false, false), false, false),
        (with(true, false, true, false), false, false),
        (with(false, true, false, true), false, false),
        (Modifiers::NONE, false, false),
    ];
    for (modifiers, control, command) in cases {
        assert_eq!(
            PrimaryKey::Control.is_held(modifiers),
            control,
            "{modifiers:?}"
        );
        assert_eq!(
            PrimaryKey::Command.is_held(modifiers),
            command,
            "{modifiers:?}"
        );
    }
    assert_eq!(PrimaryKey::default(), PrimaryKey::Control);
    assert_eq!(
        (PrimaryKey::Control.glyph(), PrimaryKey::Command.glyph()),
        ("Ctrl", "⌘")
    );
}

#[test]
fn esc_and_drilling_redraw_and_pass_on_their_effects() {
    let adds = vec![add_plugin("p.rsi", "RSI", vec![], PanePlace::New)];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let theme = dark_theme();
    let draw = draw_ctx(&theme);
    let mut palette = Palette::new();
    palette.open(None, &ctx);
    drop(commit(&mut palette, "rsi", &ctx, &draw));
    let drilled = palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw);
    assert!(drilled.used && drilled.redraw);
    assert!(
        drilled
            .effects
            .iter()
            .any(|effect| matches!(effect, PaletteEffect::UpdatePreview { .. })),
        "the form previews a contained plugin: {:?}",
        drilled.effects
    );

    let mut typed = Palette::new();
    typed.open(None, &ctx);
    drop(commit(&mut typed, "rsi", &ctx, &draw));
    let cleared = typed.input(&named_key(NamedKey::Escape), &ctx, &draw);
    assert!(cleared.used && cleared.redraw);
}

#[test]
fn a_chevron_marks_every_row_with_a_level() {
    use crate::view::tree::build_groups;
    use achart_ui::Rows as _;
    let adds = vec![plain_add()];
    let asks = vec![crate::test_support::ask_provider(
        "p.ask",
        "Analyst",
        vec![],
        crate::routing::AskSharing::Chart,
    )];
    let sources = Sources {
        add_plugins: &adds,
        ask_providers: &asks,
        ..Sources::default()
    };
    let history = History::new();
    let ctx = qctx(&sources, &history, 100);
    let rows = crate::rows::build_rows(None, "volume", &ctx).rows;
    let chevrons: Vec<(RowKind, bool)> = build_groups(&rows, None)
        .iter()
        .flat_map(|group| (0..group.len()).map(move |i| group.parts(i).chevron))
        .zip(rows.iter().map(|row| row.kind))
        .map(|(chevron, kind)| (kind, chevron))
        .collect();
    assert!(
        chevrons.contains(&(RowKind::Add, true)),
        "an Add that Enter adds at once still has inputs to drill into: {chevrons:?}"
    );
    assert!(
        chevrons.contains(&(RowKind::Ask, true)),
        "an Ask row opens its answer: {chevrons:?}"
    );
}
