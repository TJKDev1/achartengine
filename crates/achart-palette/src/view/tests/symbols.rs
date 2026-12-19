//! The `@` scope's "All sources" row and a symbol's quote at its row's end (#708).

use alloc::string::String;
use alloc::vec;

use achart_abi::catalog::{Entry, EntryKind};
use achart_abi::palette::Scope;
use achart_core::{Settings, Timestamp};
use achart_draw::input::NamedKey;
use achart_ui::RowEnd;

use super::{commit, draw_ctx, named_key, placement, qctx};
use crate::history::{History, RowId};
use crate::rows::{CatalogEntry, QuoteTrend, Sources, SymbolQuote, SymbolSearch, SymbolSource};
use crate::test_support::{dark_theme, manifest_with};
use crate::view::tree::build_groups;
use crate::view::{Palette, PaletteEffect};

fn entry(plugin: &str, id: &str) -> CatalogEntry {
    CatalogEntry {
        plugin_id: String::from(plugin),
        plugin_name: String::from(plugin),
        manifest: manifest_with(plugin, vec![]),
        bundled: false,
        installed_at: Timestamp(1),
        entry: Entry {
            id: String::from(id),
            title: String::from(id),
            detail: String::new(),
            kind: EntryKind::Symbol(String::from(id)),
            settings: Settings::new(),
            timeframes: vec![],
        },
    }
}

fn source(plugin: &str, current: bool) -> SymbolSource {
    SymbolSource {
        plugin_id: String::from(plugin),
        name: String::from(plugin),
        pinned: false,
        current,
    }
}

#[test]
fn picking_all_sources_widens_the_search_and_keeps_the_box_open() {
    let entries = vec![entry("cur", "BTCUSD"), entry("other", "BTCEUR")];
    let symbol_tabs = vec![source("cur", true), source("other", false)];
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &symbol_tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(commit(&mut palette, "btc", &ctx, &draw));
    assert_eq!(palette.rows().len(), 2, "BTCUSD, then All sources");
    // BTCUSD is selected as the default; one step down is All sources.
    drop(palette.input(&named_key(NamedKey::ArrowDown), &ctx, &draw));
    assert_eq!(
        palette.selected_row().map(|row| row.id.clone()),
        Some(RowId::all_sources())
    );
    let picked = palette.input(&named_key(NamedKey::Enter), &ctx, &draw);
    assert_eq!(
        picked.effects,
        vec![
            PaletteEffect::SymbolSearchChanged(SymbolSearch::AllSources),
            PaletteEffect::QueryChanged {
                scope: Some(Scope::Symbols),
                query: String::from("btc"),
            },
        ],
        "the host starts the other catalogs and sends them the query"
    );
    assert!(palette.is_open(), "the box stays open");
    assert_eq!(palette.symbol_search(), &SymbolSearch::AllSources);
    assert_eq!(
        palette.rows().len(),
        2,
        "both sources' entries, no All sources row"
    );
    assert_eq!(
        palette.selected_index(),
        Some(0),
        "the selection goes back to the row Enter runs"
    );

    drop(palette.close());
    assert_eq!(
        palette.symbol_search(),
        &SymbolSearch::CurrentAndPinned,
        "closing stops the other catalogs"
    );
}

/// Opens `@`, types `btc` and picks All sources.
fn widened(ctx: &crate::rows::QueryContext<'_>, draw: &crate::view::DrawContext<'_>) -> Palette {
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), ctx);
    drop(palette.draw(placement(), draw));
    drop(commit(&mut palette, "btc", ctx, draw));
    drop(palette.input(&named_key(NamedKey::ArrowDown), ctx, draw));
    drop(palette.input(&named_key(NamedKey::Enter), ctx, draw));
    assert_eq!(palette.symbol_search(), &SymbolSearch::AllSources);
    palette
}

#[test]
fn leaving_or_opening_symbols_again_goes_back_to_the_pins() {
    let entries = vec![entry("cur", "BTCUSD"), entry("other", "BTCEUR")];
    let symbol_tabs = vec![source("cur", true), source("other", false)];
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &symbol_tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));

    let mut palette = widened(&ctx, &draw);
    for _ in 0..3 {
        drop(palette.input(&named_key(NamedKey::Backspace), &ctx, &draw));
    }
    let left = palette.input(&named_key(NamedKey::Backspace), &ctx, &draw);
    assert_eq!(
        palette.scope(),
        None,
        "Backspace on the empty query leaves @"
    );
    assert_eq!(
        left.effects,
        vec![
            PaletteEffect::SymbolSearchChanged(SymbolSearch::CurrentAndPinned),
            PaletteEffect::QueryChanged {
                scope: None,
                query: String::new(),
            },
        ],
        "the host stops the catalogs All sources started"
    );
    assert_eq!(palette.symbol_search(), &SymbolSearch::CurrentAndPinned);

    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    let left = palette.input(&named_key(NamedKey::Backspace), &ctx, &draw);
    assert!(
        !left
            .effects
            .iter()
            .any(|effect| matches!(effect, PaletteEffect::SymbolSearchChanged(_))),
        "nothing to stop when the search wasn't widened"
    );

    let mut palette = widened(&ctx, &draw);
    palette.open(Some(Scope::Symbols), &ctx);
    assert_eq!(
        palette.symbol_search(),
        &SymbolSearch::CurrentAndPinned,
        "opening again starts on the current source and the pins"
    );
}

#[test]
fn a_quote_shows_its_price_and_change_at_the_rows_end() {
    let entries = vec![entry("cur", "BTCUSD")];
    let quotes = vec![SymbolQuote {
        plugin_id: String::from("cur"),
        entry_id: String::from("BTCUSD"),
        price: String::from("67,412.50"),
        change: String::from("+2.14%"),
        trend: QuoteTrend::Up,
    }];
    let sources = Sources {
        catalog_entries: &entries,
        quotes: &quotes,
        ..Sources::default()
    };
    let history = History::new();
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &qctx(&sources, &history, 100));
    let groups = build_groups(palette.rows());
    let end = groups
        .first()
        .and_then(|group| group.items.first())
        .map(|item| item.parts.end.clone());
    assert_eq!(
        end.as_deref().and_then(|end| end.get(..2)),
        Some(
            &[
                RowEnd::Text("67,412.50".into()),
                RowEnd::Text("+2.14%".into()),
            ][..]
        ),
        "price then change, before the origin"
    );
}
