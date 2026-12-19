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
        Some(RowId::symbol_level("tf:1d")),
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
fn a_symbol_row_has_a_chevron_and_its_levels_rows_none() {
    let entries = vec![entry()];
    let sources = Sources {
        catalog_entries: &entries,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let chevrons = |palette: &Palette| -> Vec<bool> {
        crate::view::tree::build_groups(palette.rows())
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
