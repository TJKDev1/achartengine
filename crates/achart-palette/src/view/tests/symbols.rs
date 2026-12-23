//! The `@` scope's "All sources" row and a symbol's quote at its row's end (#708).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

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

pub(super) fn entry(plugin: &str, id: &str) -> CatalogEntry {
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

pub(super) fn source(plugin: &str, current: bool) -> SymbolSource {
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

/// Opens `@`, types `btc` and picks All sources, the last row: Up from the first goes round to
/// it.
fn widened(ctx: &crate::rows::QueryContext<'_>, draw: &crate::view::DrawContext<'_>) -> Palette {
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), ctx);
    drop(palette.draw(placement(), draw));
    drop(commit(&mut palette, "btc", ctx, draw));
    drop(palette.input(&named_key(NamedKey::ArrowUp), ctx, draw));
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
fn a_quote_shows_its_price_and_change_coloured_by_its_trend() {
    let entries = vec![entry("cur", "A"), entry("cur", "B"), entry("cur", "C")];
    let quote = |id: &str, trend| SymbolQuote {
        plugin_id: String::from("cur"),
        entry_id: String::from(id),
        price: String::from("10.00"),
        change: String::from(id),
        trend,
    };
    let quotes = vec![
        quote("A", QuoteTrend::Up),
        quote("B", QuoteTrend::Down),
        quote("C", QuoteTrend::Flat),
    ];
    let sources = Sources {
        catalog_entries: &entries,
        quotes: &quotes,
        ..Sources::default()
    };
    let history = History::new();
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &qctx(&sources, &history, 100));
    let groups = build_groups(palette.rows(), palette.scope());
    let ends: Vec<_> = groups
        .iter()
        .flat_map(|group| group.items.iter())
        .map(|item| item.parts.end.get(..2).map(<[RowEnd<'_>]>::to_vec))
        .collect();
    let change = |text: &'static str, rising| RowEnd::Change {
        text: text.into(),
        rising,
    };
    let price = RowEnd::Text("10.00".into());
    assert_eq!(
        ends,
        [
            Some(vec![price.clone(), change("A", Some(true))]),
            Some(vec![price.clone(), change("B", Some(false))]),
            Some(vec![price, change("C", None)]),
        ],
        "price then change, before the origin"
    );
}

fn tabbed_sources() -> (Vec<CatalogEntry>, Vec<SymbolSource>) {
    let entries = vec![
        entry("cur", "BTCUSD"),
        entry("kraken", "XBTUSD"),
        entry("binance", "BTCUSDT"),
    ];
    let mut binance = source("binance", false);
    binance.pinned = true;
    // Listed current, Kraken, Binance; Binance is pinned, so its tab comes first.
    let tabs = vec![source("cur", true), source("kraken", false), binance];
    (entries, tabs)
}

fn shift_tab() -> achart_draw::input::Input {
    achart_draw::input::Input::Key(achart_draw::input::KeyEvent {
        key: achart_draw::input::Key::Named(NamedKey::Tab),
        unmodified: achart_draw::input::Key::Named(NamedKey::Tab),
        state: achart_draw::input::KeyState::Pressed,
        modifiers: achart_draw::input::Modifiers::SHIFT,
    })
}

#[test]
fn tab_steps_through_pinned_then_each_source_and_back() {
    let (entries, tabs) = tabbed_sources();
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    let titles = |palette: &Palette| -> Vec<String> {
        palette.rows().iter().map(|row| row.title.clone()).collect()
    };
    assert_eq!(
        titles(&palette),
        ["BTCUSDT", "BTCUSD"],
        "Pinned: the pins and the current source"
    );
    let source = |plugin: &str| SymbolSearch::Source(String::from(plugin));
    let mut seen = Vec::new();
    for _ in 0..4 {
        let stepped = palette.input(&named_key(NamedKey::Tab), &ctx, &draw);
        assert!(
            stepped.used && stepped.redraw,
            "the box takes Tab and draws the new tab"
        );
        assert_eq!(
            stepped.effects,
            vec![
                PaletteEffect::SymbolSearchChanged(palette.symbol_search().clone()),
                PaletteEffect::QueryChanged {
                    scope: Some(Scope::Symbols),
                    query: String::new(),
                },
            ]
        );
        seen.push((palette.symbol_search().clone(), titles(&palette)));
    }
    assert_eq!(
        seen,
        [
            (source("binance"), vec![String::from("BTCUSDT")]),
            (source("cur"), vec![String::from("BTCUSD")]),
            (source("kraken"), vec![String::from("XBTUSD")]),
            (SymbolSearch::CurrentAndPinned, titles(&palette)),
        ],
        "the pinned source first, then the others as listed, then round to Pinned"
    );
    drop(palette.input(&shift_tab(), &ctx, &draw));
    assert_eq!(
        palette.symbol_search(),
        &source("kraken"),
        "Shift Tab goes back"
    );
}

#[test]
fn outside_symbols_tab_steps_no_tab() {
    let (entries, tabs) = tabbed_sources();
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut unscoped = Palette::new();
    unscoped.open(None, &ctx);
    drop(unscoped.draw(placement(), &draw));
    let tab = unscoped.input(&named_key(NamedKey::Tab), &ctx, &draw);
    assert!(
        !tab.effects
            .iter()
            .any(|effect| matches!(effect, PaletteEffect::SymbolSearchChanged(_))),
        "outside @ there are no tabs"
    );
}

#[test]
fn the_pin_control_and_chord_pin_the_tabs_source() {
    let (entries, tabs) = tabbed_sources();
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    assert!(
        palette.pin_pressed().is_empty(),
        "the Pinned tab has no pin"
    );
    let said = |palette: &mut Palette| {
        let frame = palette.draw(placement(), &draw);
        frame.semantic.map(|root| {
            let mut names = Vec::new();
            collect(&root, &mut names);
            names
        })
    };
    let has = |names: &Option<Vec<String>>, name: &str| {
        names
            .as_ref()
            .is_some_and(|names| names.iter().any(|seen| seen == name))
    };
    let first = said(&mut palette);
    assert!(
        has(&first, "Pinned") && has(&first, "kraken") && !has(&first, "Pin"),
        "the tabs, and no pin control on Pinned: {first:?}"
    );

    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    assert!(
        has(&said(&mut palette), "Pin binance"),
        "the label stays Pin while Binance is pinned"
    );
    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    assert!(has(&said(&mut palette), "Pin kraken"), "Kraken isn't");
    let kraken = vec![PaletteEffect::TogglePin {
        plugin: String::from("kraken"),
    }];
    assert_eq!(palette.pin_pressed(), kraken, "the chord");
}

#[test]
fn clicks_on_the_pin_and_the_tabs_keep_the_keyboard_in_the_query() {
    let (entries, tabs) = tabbed_sources();
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    for _ in 0..3 {
        drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    }
    let kraken = vec![PaletteEffect::TogglePin {
        plugin: String::from("kraken"),
    }];
    let clicked = click_exact(&mut palette, &ctx, &draw, "Pin kraken");
    assert_eq!(clicked.effects, kraken, "the control");
    let pinned = click_exact(&mut palette, &ctx, &draw, "Pinned");
    assert_eq!(
        pinned.effects.first(),
        Some(&PaletteEffect::SymbolSearchChanged(
            SymbolSearch::CurrentAndPinned
        )),
        "a click on a tab shows it"
    );
    let again = click_exact(&mut palette, &ctx, &draw, "Pinned");
    assert!(again.effects.is_empty(), "the tab shown already");
    let typed = commit(&mut palette, "btc", &ctx, &draw);
    assert!(
        typed.effects.iter().any(
            |effect| matches!(effect, PaletteEffect::QueryChanged { query, .. } if query == "btc")
        ),
        "the query field keeps the keyboard after a click on the tabs"
    );
    let tab = palette.input(&named_key(NamedKey::Tab), &ctx, &draw);
    assert!(
        tab.effects
            .contains(&PaletteEffect::SymbolSearchChanged(SymbolSearch::Source(
                String::from("binance")
            ))),
        "and Tab still steps"
    );
}

fn collect(node: &achart_draw::semantic::Node, out: &mut Vec<String>) {
    out.push(node.name.clone());
    for child in &node.children {
        collect(child, out);
    }
}

fn find_exact<'a>(
    node: &'a achart_draw::semantic::Node,
    name: &str,
) -> Option<&'a achart_draw::semantic::Node> {
    if node.name == name {
        return Some(node);
    }
    node.children
        .iter()
        .find_map(|child| find_exact(child, name))
}

/// Clicks the middle of the node named exactly `name`, returning the press's and the release's
/// effects together.
fn click_exact(
    palette: &mut Palette,
    ctx: &crate::rows::QueryContext<'_>,
    draw: &crate::view::DrawContext<'_>,
    name: &str,
) -> crate::view::PaletteResponse {
    let frame = palette.draw(placement(), draw);
    let rect = frame
        .semantic
        .as_ref()
        .and_then(|root| find_exact(root, name))
        .map(|node| node.rect);
    assert!(rect.is_some(), "{name} is drawn");
    let rect = rect.unwrap_or(frame.rect);
    let (x, y) = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    let primary = achart_draw::input::Button::Primary;
    let pressed = achart_draw::input::PointerAction::Pressed(primary);
    let mut response = palette.input(&super::pointer(pressed, x, y), ctx, draw);
    let released = achart_draw::input::PointerAction::Released(primary);
    let lifted = palette.input(&super::pointer(released, x, y), ctx, draw);
    response.effects.extend(lifted.effects);
    response
}

const PRESSED: achart_draw::input::KeyState = achart_draw::input::KeyState::Pressed;

fn tab_with(
    modifiers: achart_draw::input::Modifiers,
    state: achart_draw::input::KeyState,
) -> achart_draw::input::Input {
    achart_draw::input::Input::Key(achart_draw::input::KeyEvent {
        key: achart_draw::input::Key::Named(NamedKey::Tab),
        unmodified: achart_draw::input::Key::Named(NamedKey::Tab),
        state,
        modifiers,
    })
}

#[test]
fn only_a_bare_or_shifted_tab_press_steps() {
    let (entries, tabs) = tabbed_sources();
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    let held = |control, alt, meta| achart_draw::input::Modifiers {
        shift: false,
        control,
        alt,
        meta,
    };
    for (name, event) in [
        ("Ctrl Tab", tab_with(held(true, false, false), PRESSED)),
        ("Alt Tab", tab_with(held(false, true, false), PRESSED)),
        ("Meta Tab", tab_with(held(false, false, true), PRESSED)),
        (
            "a release",
            tab_with(
                achart_draw::input::Modifiers::NONE,
                achart_draw::input::KeyState::Released,
            ),
        ),
    ] {
        drop(palette.input(&event, &ctx, &draw));
        assert_eq!(
            palette.symbol_search(),
            &SymbolSearch::CurrentAndPinned,
            "{name} leaves the tabs"
        );
    }
}

#[test]
fn after_all_sources_tab_starts_from_either_end_and_pin_does_nothing() {
    let (entries, tabs) = tabbed_sources();
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let source = |plugin: &str| SymbolSearch::Source(String::from(plugin));

    let mut palette = widened(&ctx, &draw);
    assert!(palette.pin_pressed().is_empty(), "All sources has no pin");
    let frame = palette.draw(placement(), &draw);
    let selected_tabs = frame
        .semantic
        .as_ref()
        .and_then(|root| find_exact(root, "Sources"))
        .map(|strip| {
            strip
                .children
                .iter()
                .filter(|option| option.states.selected)
                .count()
        });
    assert_eq!(selected_tabs, Some(0), "no tab shows All sources");
    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    assert_eq!(
        palette.symbol_search(),
        &source("binance"),
        "Tab: the first source"
    );

    let mut palette = widened(&ctx, &draw);
    drop(palette.input(&shift_tab(), &ctx, &draw));
    assert_eq!(
        palette.symbol_search(),
        &source("kraken"),
        "Shift Tab: the last"
    );
}

#[test]
fn a_tab_the_host_drops_goes_back_to_pinned() {
    let (entries, tabs) = tabbed_sources();
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    assert_eq!(
        palette.symbol_search(),
        &SymbolSearch::Source(String::from("binance"))
    );
    let fewer: Vec<SymbolSource> = tabs
        .iter()
        .filter(|tab| tab.plugin_id != "binance")
        .cloned()
        .collect();
    let without = Sources {
        symbol_tabs: &fewer,
        ..sources
    };
    palette.refresh(&qctx(&without, &history, 100));
    assert_eq!(palette.symbol_search(), &SymbolSearch::CurrentAndPinned);
    assert!(palette.pin_pressed().is_empty(), "nothing left to pin");
    assert_eq!(
        palette
            .rows()
            .iter()
            .map(|row| row.title.as_str())
            .collect::<Vec<_>>(),
        ["BTCUSDT", "BTCUSD"],
        "the Pinned tab's rows: the current source, and Binance, which has no tab now"
    );
}

#[test]
fn a_pinned_sources_pin_is_drawn_on_and_an_unpinned_ones_plain() {
    let (entries, tabs) = tabbed_sources();
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    drop(palette.draw(placement(), &draw));
    // Each look: the selected-option fills drawn (the shown tab's, plus the pin's when on) and
    // whether a screen reader hears the pin as checked.
    let look = |palette: &mut Palette, name: &str| {
        let frame = palette.draw(placement(), &draw);
        let fills = super::count_token_fills(
            &frame.commands,
            achart_draw::theme::ColorToken::SelectedOption,
        );
        let checked = frame
            .semantic
            .as_ref()
            .and_then(|root| find_exact(root, name))
            .and_then(|pin| pin.states.checked);
        (fills, checked)
    };
    // Binance's tab: it's pinned.
    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    let pinned = look(&mut palette, "Pin binance");
    // Kraken's tab: it isn't.
    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    let unpinned = look(&mut palette, "Pin kraken");
    assert_eq!(pinned, (2, Some(true)), "the tab and the pin, which is on");
    assert_eq!(
        unpinned,
        (1, Some(false)),
        "the tab alone; the pin is plain and reads as a toggle that is off"
    );
}

/// The polylines drawn inside `rect`, as point lists.
fn lines_in(commands: &[achart_draw::Command], rect: achart_draw::Rect) -> Vec<Vec<(f32, f32)>> {
    let mut out = Vec::new();
    for command in commands {
        match command {
            achart_draw::Command::Polyline { points, .. }
                if points.iter().all(|p| {
                    p.x >= rect.x
                        && p.x <= rect.x + rect.width
                        && p.y >= rect.y
                        && p.y <= rect.y + rect.height
                }) =>
            {
                out.push(points.iter().map(|p| (p.x, p.y)).collect());
            }
            achart_draw::Command::Clip { commands, .. } => out.extend(lines_in(commands, rect)),
            achart_draw::Command::Polyline { .. }
            | achart_draw::Command::FillRects { .. }
            | achart_draw::Command::FillTriangles { .. }
            | achart_draw::Command::StrokeRects { .. }
            | achart_draw::Command::Segments { .. }
            | achart_draw::Command::Shadow { .. }
            | achart_draw::Command::Text { .. } => {}
        }
    }
    out
}

#[test]
fn the_pin_control_draws_the_pushpin() {
    let (entries, tabs) = tabbed_sources();
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &tabs,
        ..Sources::default()
    };
    let (history, theme) = (History::new(), dark_theme());
    let (ctx, draw) = (qctx(&sources, &history, 100), draw_ctx(&theme));
    let mut palette = Palette::new();
    palette.open(Some(Scope::Symbols), &ctx);
    // `Icon::PIN`'s head: seven points round and closed, 8 units wide for 7 high on its
    // 16-unit grid, whatever size the button draws it.
    let heads = |palette: &mut Palette| {
        let frame = palette.draw(placement(), &draw);
        let everywhere = achart_draw::Rect {
            x: -1.0e6,
            y: -1.0e6,
            width: 2.0e6,
            height: 2.0e6,
        };
        lines_in(&frame.commands, everywhere)
            .into_iter()
            .filter(|line| {
                let xs = line.iter().map(|p| p.0);
                let ys = line.iter().map(|p| p.1);
                let width = xs.clone().fold(f32::MIN, f32::max) - xs.fold(f32::MAX, f32::min);
                let height = ys.clone().fold(f32::MIN, f32::max) - ys.fold(f32::MAX, f32::min);
                line.len() == 7
                    && line.first() == line.last()
                    && (width / height - 8.0 / 7.0).abs() < 0.01
            })
            .count()
    };
    assert_eq!(heads(&mut palette), 0, "the Pinned tab has no pin control");
    drop(palette.input(&named_key(NamedKey::Tab), &ctx, &draw));
    assert_eq!(heads(&mut palette), 1, "a source's tab shows the pushpin");
}
