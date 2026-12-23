//! Drilling into a symbol: → opens its level, Enter runs a row, Esc, ← and Back go up (#708).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::catalog::{Entry, EntryKind, TimeUnit, Timeframe};
use achart_abi::palette::Scope;
use achart_abi::settings_schema::{FieldKind, Group, GroupRole, SettingsSchema};
use achart_core::{Setting, Settings, Timestamp};
use achart_draw::input::NamedKey;

use super::{commit, draw_ctx, named_key, placement, qctx};
use crate::history::{History, RowId};
use crate::query::{IntentAction, IntentContext, IntentRow, Intents};
use crate::rows::{AppCommand, CatalogEntry, PaletteAction, QueryContext, Sources};
use crate::test_support::{app_cmd, dark_theme, field, manifest_with};
use crate::view::{DrawContext, Palette, PaletteEffect, PaletteLevel};

fn entry() -> CatalogEntry {
    let timeframe = |count, unit| Timeframe {
        count,
        unit,
        settings: Settings::new(),
    };
    CatalogEntry {
        plugin_id: String::from("src.cb"),
        plugin_name: String::from("Coinbase"),
        manifest: manifest_with("src.cb", vec![]),
        bundled: false,
        installed_at: Timestamp(1),
        entry: Entry {
            id: String::from("BTC-USD"),
            title: String::from("BTC-USD"),
            detail: String::new(),
            kind: EntryKind::Symbol(String::from("BTC-USD")),
            settings: Settings::new(),
            timeframes: vec![timeframe(1, TimeUnit::Hours), timeframe(1, TimeUnit::Days)],
        },
    }
}

fn alert() -> AppCommand {
    let mut alert = app_cmd("app.alert", "Add alert");
    alert.command = alert.command.with_parameters(SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: String::from("Alert"),
            role: GroupRole::Inputs,
            fields: vec![field(
                "symbol",
                "Symbol",
                FieldKind::Text {
                    default: String::new(),
                },
            )],
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    });
    alert
}

fn titles(palette: &Palette) -> Vec<&str> {
    palette
        .rows()
        .iter()
        .map(|row| row.title.as_str())
        .collect()
}

/// Opens `@`, types `btc` and presses → on the symbol row.
fn drilled(ctx: &QueryContext<'_>, draw: &DrawContext<'_>) -> (Palette, Vec<PaletteEffect>) {
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), ctx);
    drop(palette.draw(placement(), draw));
    drop(commit(&mut palette, "btc", ctx, draw));
    let drilled = palette.input(&named_key(NamedKey::ArrowRight), ctx, draw);
    assert!(drilled.used && drilled.redraw, "→ is the box's");
    (palette, drilled.effects)
}

#[test]
fn right_arrow_on_a_symbol_opens_its_timeframes_and_commands() {
    let entries = vec![entry()];
    let commands = vec![alert()];
    let symbol_commands = vec![String::from("app.alert")];
    let sources = Sources {
        catalog_entries: &entries,
        app_commands: &commands,
        symbol_commands: &symbol_commands,
        chart_timeframe: Some("1d"),
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let (mut palette, effects) = drilled(&ctx, &draw);
    assert!(effects.is_empty(), "opening the level runs nothing");
    assert_eq!(
        palette.level(),
        &PaletteLevel::Symbol {
            title: String::from("BTC-USD")
        }
    );
    assert_eq!(titles(&palette), ["1h", "1d", "Add alert"]);
    assert_eq!(
        palette.selected_row().map(|row| row.id.clone()),
        Some(RowId::for_symbol("src.cb", "BTC-USD", "tf:1d")),
        "on the chart's timeframe"
    );
    palette.refresh(&ctx);
    assert_eq!(
        titles(&palette),
        ["1h", "1d", "Add alert"],
        "a catalog answering keeps the level"
    );

    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    let ran = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert_eq!(
        ran.effects.first(),
        Some(&PaletteEffect::Activate(PaletteAction::RunAppCommand {
            command: String::from("app.alert"),
            arguments: Some(Settings::new().with("symbol", Setting::Str(String::from("BTC-USD")))),
        })),
        "Add alert on this symbol"
    );
    assert!(!palette.is_open(), "and the box closes");

    let (mut palette, _) = drilled(&ctx, &draw);
    let opened = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert_eq!(
        opened.effects.first(),
        Some(&PaletteEffect::Activate(PaletteAction::OpenCatalogEntry {
            plugin: String::from("src.cb"),
            entry_id: String::from("BTC-USD"),
            timeframe: Some(1),
        })),
        "Enter opens the symbol on the selected timeframe"
    );
}

#[test]
fn escape_left_arrow_and_back_return_to_the_query() {
    let entries = vec![entry()];
    let sources = Sources {
        catalog_entries: &entries,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    for key in [NamedKey::Escape, NamedKey::ArrowLeft] {
        let (mut palette, _) = drilled(&ctx, &draw);
        let back = palette.input(&named_key(key), &ctx, &draw);
        assert!(back.used && back.redraw && back.effects.is_empty());
        assert_eq!(palette.level(), &PaletteLevel::Search, "{key:?} goes up");
        assert!(palette.is_open(), "{key:?} leaves the box open");
        assert_eq!(palette.query(), "btc", "the query waited");
        assert_eq!(titles(&palette), ["BTC-USD"], "with its rows");
    }

    let (mut palette, _) = drilled(&ctx, &draw);
    let frame = palette.draw(placement(), &draw);
    let back = frame
        .semantic
        .as_ref()
        .and_then(|root| super::find_label(root, "Back"))
        .map(|node| node.rect);
    assert!(back.is_some(), "the head has Back");
    let rect = back.unwrap_or(frame.rect);
    let (x, y) = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    let primary = achart_draw::input::Button::Primary;
    let pressed = achart_draw::input::PointerAction::Pressed(primary);
    drop(palette.input(&super::pointer(pressed, x, y), &ctx, &draw));
    let released = achart_draw::input::PointerAction::Released(primary);
    drop(palette.input(&super::pointer(released, x, y), &ctx, &draw));
    assert_eq!(palette.level(), &PaletteLevel::Search, "Back goes up");
}

#[test]
fn a_symbol_row_shows_a_chevron_and_its_levels_rows_do_not() {
    let entries = vec![entry()];
    let sources = Sources {
        catalog_entries: &entries,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let chevrons = |palette: &Palette| -> Vec<bool> {
        crate::view::tree::build_groups(palette.rows(), palette.scope())
            .iter()
            .flat_map(|group| group.items.iter())
            .map(|item| item.parts.chevron)
            .collect()
    };
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "btc", &ctx, &draw));
    assert_eq!(chevrons(&palette), [true], "→ opens the symbol's level");
    drop(palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
    assert_eq!(
        chevrons(&palette),
        [false, false],
        "its timeframes open nothing more"
    );
}

fn entry_titled(id: &str) -> CatalogEntry {
    let mut entry = entry();
    entry.entry.id = String::from(id);
    entry.entry.title = String::from(id);
    entry.entry.kind = EntryKind::Symbol(String::from(id));
    entry
}

fn held(
    named: NamedKey,
    state: achart_draw::input::KeyState,
    control: bool,
) -> achart_draw::input::Input {
    achart_draw::input::Input::Key(achart_draw::input::KeyEvent {
        key: achart_draw::input::Key::Named(named),
        unmodified: achart_draw::input::Key::Named(named),
        state,
        modifiers: achart_draw::input::Modifiers {
            control,
            ..achart_draw::input::Modifiers::NONE
        },
    })
}

#[test]
fn going_back_up_keeps_the_selection_and_puts_the_caret_at_the_end() {
    let entries = vec![entry_titled("BTC-EUR"), entry_titled("BTC-USD")];
    let sources = Sources {
        catalog_entries: &entries,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "btc", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    let usd = Some(RowId::catalog_entry("src.cb", "BTC-USD"));
    assert_eq!(palette.selected_row().map(|row| row.id.clone()), usd);
    for round in 0..2 {
        drop(palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
        assert_eq!(
            palette.level(),
            &PaletteLevel::Symbol {
                title: String::from("BTC-USD")
            },
            "round {round}: → opens the selected symbol"
        );
        // Drawing the level, which has no query field, drops the field's caret.
        drop(palette.draw(placement(), &draw));
        drop(palette.input(&named_key(NamedKey::Escape), &ctx, &draw));
        drop(palette.draw(placement(), &draw));
        assert_eq!(
            palette.selected_row().map(|row| row.id.clone()),
            usd,
            "round {round}: the selection waited"
        );
    }
    drop(commit(&mut palette, "x", &ctx, &draw));
    assert_eq!(palette.query(), "btcx", "typing goes on at the end");
}

/// An app that offers to open BTC-USD for any query.
#[derive(Debug)]
struct OpensBtcUsd;

impl Intents for OpensBtcUsd {
    fn parse(&self, _context: IntentContext<'_>) -> Vec<IntentRow> {
        vec![IntentRow {
            id: String::from("open"),
            title: String::from("Open BTC-USD"),
            hint: String::new(),
            action: IntentAction::OpenSymbol {
                plugin: String::from("src.cb"),
                entry_id: String::from("BTC-USD"),
                timeframe: None,
            },
        }]
    }
}

#[test]
fn the_selection_follows_a_symbol_row_to_the_intent_that_replaces_it() {
    let entries = vec![entry_titled("BTC-EUR"), entry_titled("BTC-USD")];
    let sources = Sources {
        catalog_entries: &entries,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "btc", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    let selected = |palette: &Palette| palette.selected_row().map(|row| row.id.clone());
    assert_eq!(
        selected(&palette),
        Some(RowId::catalog_entry("src.cb", "BTC-USD"))
    );

    let with_intent = QueryContext {
        intents: &OpensBtcUsd,
        ..ctx
    };
    palette.refresh(&with_intent);
    assert_eq!(
        selected(&palette),
        Some(RowId::intent("open")),
        "the row that opens the same symbol"
    );

    let nothing = Sources::default();
    palette.refresh(&qctx(&nothing, &history, 100));
    assert_eq!(selected(&palette), None, "no row opens it any more");
}

#[test]
fn the_level_takes_only_a_plain_enter_or_esc_press() {
    let entries = vec![entry()];
    let sources = Sources {
        catalog_entries: &entries,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let runs = |effects: &[PaletteEffect]| {
        effects
            .iter()
            .any(|effect| matches!(effect, PaletteEffect::Activate(_)))
    };
    for (name, key) in [
        (
            "a repeat",
            held(
                NamedKey::Enter,
                achart_draw::input::KeyState::Repeated,
                false,
            ),
        ),
        (
            "Ctrl Enter",
            held(NamedKey::Enter, achart_draw::input::KeyState::Pressed, true),
        ),
        (
            "Ctrl Esc",
            held(
                NamedKey::Escape,
                achart_draw::input::KeyState::Pressed,
                true,
            ),
        ),
        (
            "a held Esc",
            held(
                NamedKey::Escape,
                achart_draw::input::KeyState::Repeated,
                false,
            ),
        ),
    ] {
        let (mut palette, _) = drilled(&ctx, &draw);
        let response = palette.input(&key, &ctx, &draw);
        assert!(!runs(&response.effects), "{name} runs nothing");
        assert!(
            matches!(palette.level(), PaletteLevel::Symbol { .. }),
            "{name} stays on the level"
        );
    }
}

#[test]
fn a_row_that_named_a_timeframe_starts_its_level_there() {
    let entries = vec![entry()];
    let sources = Sources {
        catalog_entries: &entries,
        chart_timeframe: Some("1d"),
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "btc 1h", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
    assert_eq!(
        palette.selected_row().map(|row| row.id.clone()),
        Some(RowId::for_symbol("src.cb", "BTC-USD", "tf:1h")),
        "`btc 1h` starts on 1h, not the chart's 1d"
    );
}

#[test]
fn an_entry_with_nothing_to_list_opens_at_once() {
    let mut bare = entry();
    bare.entry.timeframes.clear();
    let entries = vec![bare];
    let sources = Sources {
        catalog_entries: &entries,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let (palette, effects) = drilled(&ctx, &draw);
    assert_eq!(
        effects.first(),
        Some(&PaletteEffect::Activate(PaletteAction::OpenCatalogEntry {
            plugin: String::from("src.cb"),
            entry_id: String::from("BTC-USD"),
            timeframe: None,
        })),
        "no timeframes and no commands: → opens the symbol"
    );
    assert!(!palette.is_open());
}

#[test]
fn a_timeframe_the_entry_no_longer_lists_starts_on_the_first() {
    let entries = vec![entry()];
    let sources = Sources {
        catalog_entries: &entries,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    // The row names 1d, the entry's second timeframe.
    drop(commit(&mut palette, "btc 1d", &ctx, &draw));
    // The catalog's answer since lists 1h alone, and the app offers Add alert.
    let mut fewer = entry();
    fewer.entry.timeframes.truncate(1);
    let entries = vec![fewer];
    let commands = vec![alert()];
    let symbol_commands = vec![String::from("app.alert")];
    let now = Sources {
        catalog_entries: &entries,
        app_commands: &commands,
        symbol_commands: &symbol_commands,
        ..Sources::default()
    };
    let ctx = qctx(&now, &history, 100);
    drop(palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
    assert_eq!(
        palette.selected_row().map(|row| row.id.clone()),
        Some(RowId::for_symbol("src.cb", "BTC-USD", "tf:1h")),
        "never Add alert, which sits where 1d was"
    );
}

#[test]
fn enter_on_back_goes_up_and_page_down_moves_to_the_last_row() {
    let entries = vec![entry()];
    let sources = Sources {
        catalog_entries: &entries,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let runs = |effects: &[PaletteEffect]| {
        effects
            .iter()
            .any(|effect| matches!(effect, PaletteEffect::Activate(_)))
    };
    let (mut palette, _) = drilled(&ctx, &draw);
    drop(palette.draw(placement(), &draw));
    let tab = palette.input(&named_key(NamedKey::Tab), &ctx, &draw);
    assert!(tab.used, "the level's controls take Tab");
    let enter = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert!(!runs(&enter.effects), "Enter on Back runs no row");
    assert_eq!(palette.level(), &PaletteLevel::Search, "it goes back up");

    let (mut palette, _) = drilled(&ctx, &draw);
    drop(palette.input(&named_key(NamedKey::PageDown), &ctx, &draw));
    assert_eq!(
        palette.selected_index(),
        Some(1),
        "Page Down moves to the last row"
    );
}

#[test]
fn the_level_heads_its_timeframes_and_actions() {
    let entries = vec![entry()];
    let commands = vec![alert()];
    let symbol_commands = vec![String::from("app.alert")];
    let sources = Sources {
        catalog_entries: &entries,
        app_commands: &commands,
        symbol_commands: &symbol_commands,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let (mut palette, _) = drilled(&ctx, &draw);
    let frame = palette.draw(placement(), &draw);
    let mut texts = Vec::new();
    let mut stack: Vec<&achart_draw::semantic::Node> = frame.semantic.iter().collect();
    while let Some(node) = stack.pop() {
        if node.role == achart_draw::semantic::Role::Text {
            texts.push(node.name.clone());
        }
        if node.role != achart_draw::semantic::Role::List {
            stack.extend(node.children.iter().rev());
        }
    }
    let headings: Vec<&str> = texts
        .iter()
        .map(String::as_str)
        .filter(|text| ["Timeframes", "Actions", "Symbols", "Commands"].contains(text))
        .collect();
    assert_eq!(headings, ["Timeframes", "Actions"], "{texts:?}");
}

#[test]
fn going_back_up_from_a_form_puts_the_caret_at_the_end_of_the_query() {
    let adds = vec![crate::test_support::add_plugin(
        "achart.rsi",
        "RSI",
        vec![],
        achart_abi::palette::PanePlace::New,
    )];
    let sources = Sources {
        add_plugins: &adds,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Add), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "rsi", &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
    assert!(
        matches!(palette.level(), PaletteLevel::Form { .. }),
        "→ opens the form"
    );
    // Drawing the form, which has no query field, drops the field's caret.
    drop(palette.draw(placement(), &draw));
    drop(palette.input(&named_key(NamedKey::Escape), &ctx, &draw));
    assert_eq!(palette.level(), &PaletteLevel::Search);
    drop(palette.draw(placement(), &draw));
    assert_eq!(
        palette.ui.caret(crate::view::QUERY_FIELD),
        Some("rsi".len()),
        "the caret is back at the end"
    );
    drop(palette.input(&named_key(NamedKey::ArrowRight), &ctx, &draw));
    assert!(
        matches!(palette.level(), PaletteLevel::Form { .. }),
        "so → opens the form again"
    );
}
