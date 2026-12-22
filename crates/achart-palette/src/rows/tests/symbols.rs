//! The `@` scope's sources, pins, "All sources", quotes and providers' symbol rows (#708).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::catalog::EntryKind;
use achart_abi::palette::{Row as ProviderRow, RowAction, Scope};

use super::{qctx, sample_entry, search_provider};
use crate::history::{History, RowId};
use crate::rows::{
    CatalogEntry, PaletteAction, ProviderStatus, QuoteTrend, RowIcon, RowKind, Sources,
    SymbolQuote, SymbolSearch, SymbolSource, build_rows, build_rows_with,
};

fn entry_from(plugin: &str, id: &str) -> CatalogEntry {
    let mut entry = sample_entry(id, id);
    entry.plugin_id = String::from(plugin);
    entry.plugin_name = String::from(plugin);
    entry
}

fn source(plugin: &str, pinned: bool, current: bool) -> SymbolSource {
    SymbolSource {
        plugin_id: String::from(plugin),
        name: String::from(plugin),
        pinned,
        current,
    }
}

/// The current source `cur`, a pinned `pin`, and `other`, which is neither.
fn three_sources() -> Vec<SymbolSource> {
    vec![
        source("cur", false, true),
        source("pin", true, false),
        source("other", false, false),
    ]
}

/// The row ids `symbols` shows in `@` for `query`.
fn ids(sources: &Sources<'_>, symbols: &SymbolSearch, query: &str) -> Vec<String> {
    let history = History::new();
    build_rows_with(
        Some(Scope::Symbols),
        symbols,
        query,
        &qctx(sources, &history, 100),
    )
    .rows
    .into_iter()
    .map(|row| String::from(row.id.as_str()))
    .collect()
}

#[test]
fn a_search_reaches_the_current_source_and_the_pins_all_or_one_tab() {
    let sources = three_sources();
    let reached = |search: SymbolSearch| search.reached(&sources);
    assert_eq!(reached(SymbolSearch::CurrentAndPinned), ["cur", "pin"]);
    assert_eq!(reached(SymbolSearch::AllSources), ["cur", "pin", "other"]);
    assert_eq!(
        reached(SymbolSearch::Source(String::from("other"))),
        ["other"]
    );
    let unlisted = |search: &SymbolSearch| search.reaches(&sources, "files");
    assert!(
        unlisted(&SymbolSearch::CurrentAndPinned) && unlisted(&SymbolSearch::AllSources),
        "a source without a tab isn't filtered out"
    );
    assert!(
        !unlisted(&SymbolSearch::Source(String::from("cur"))),
        "another source's tab shows only its own"
    );
}

#[test]
fn the_symbols_scope_shows_the_sources_the_search_reaches() {
    let symbol_tabs = three_sources();
    let entries = vec![
        entry_from("cur", "BTC1"),
        entry_from("pin", "BTC2"),
        entry_from("other", "BTC3"),
    ];
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &symbol_tabs,
        ..Sources::default()
    };
    let symbol = |plugin: &str, id: &str| String::from(RowId::catalog_entry(plugin, id).as_str());
    let all_sources = String::from(RowId::all_sources().as_str());
    assert_eq!(
        ids(&sources, &SymbolSearch::CurrentAndPinned, "btc"),
        [symbol("cur", "BTC1"), symbol("pin", "BTC2"), all_sources],
        "the Pinned tab, then All sources"
    );
    assert_eq!(
        ids(&sources, &SymbolSearch::AllSources, "btc"),
        [
            symbol("cur", "BTC1"),
            symbol("other", "BTC3"),
            symbol("pin", "BTC2")
        ],
        "every source, tied rows by id, with no All sources row"
    );
    assert_eq!(
        ids(
            &sources,
            &SymbolSearch::Source(String::from("other")),
            "btc"
        ),
        [symbol("other", "BTC3")],
        "one tab"
    );
    assert_eq!(
        ids(&sources, &SymbolSearch::Source(String::from("pin")), ""),
        [symbol("pin", "BTC2")],
        "a tab lists its own entries for an empty query"
    );
    assert_eq!(
        ids(&sources, &SymbolSearch::CurrentAndPinned, ""),
        [symbol("cur", "BTC1"), symbol("pin", "BTC2")],
        "the Pinned tab for an empty query, with no All sources row"
    );
    let history = History::new();
    let unscoped = build_rows(None, "btc", &qctx(&sources, &history, 100));
    assert_eq!(
        unscoped.rows.len(),
        3,
        "outside @ every entry the host holds shows, and no All sources row"
    );
}

#[test]
fn all_sources_shows_only_while_a_source_is_left_out_and_is_never_default() {
    let entries = vec![entry_from("cur", "BTC1")];
    let all_reached = vec![source("cur", false, true), source("pin", true, false)];
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &all_reached,
        ..Sources::default()
    };
    assert_eq!(
        ids(&sources, &SymbolSearch::CurrentAndPinned, "btc"),
        [String::from(RowId::catalog_entry("cur", "BTC1").as_str())],
        "no row when the pins cover every source"
    );
    let symbol_tabs = three_sources();
    let sources = Sources {
        catalog_entries: &[],
        symbol_tabs: &symbol_tabs,
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows_with(
        Some(Scope::Symbols),
        &SymbolSearch::CurrentAndPinned,
        "zzz",
        &qctx(&sources, &history, 100),
    );
    let row = built.rows.first();
    assert_eq!(
        row.map(|row| (row.kind, row.icon, row.title.as_str(), &row.action)),
        Some((
            RowKind::AllSources,
            RowIcon::Search,
            "All sources",
            &PaletteAction::SearchAllSources
        )),
        "the row when nothing matched"
    );
    assert!(
        built.default_enter.is_none() && row.is_some_and(|row| !row.can_be_default),
        "Enter never runs it"
    );
}

fn quote(plugin: &str, entry: &str, price: &str) -> SymbolQuote {
    SymbolQuote {
        plugin_id: String::from(plugin),
        entry_id: String::from(entry),
        price: String::from(price),
        change: String::from("+1.00%"),
        trend: QuoteTrend::Up,
    }
}

#[test]
fn a_symbol_row_carries_the_quote_the_host_holds_for_its_entry() {
    let entries = vec![entry_from("cur", "BTC1"), entry_from("cur", "BTC2")];
    let quotes = vec![quote("cur", "BTC1", "100"), quote("pin", "BTC2", "200")];
    let sources = Sources {
        catalog_entries: &entries,
        quotes: &quotes,
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows(Some(Scope::Symbols), "btc", &qctx(&sources, &history, 100));
    let prices: Vec<(&str, Option<&str>)> = built
        .rows
        .iter()
        .map(|row| {
            (
                row.title.as_str(),
                row.quote.as_ref().map(|quote| quote.price.as_str()),
            )
        })
        .collect();
    assert_eq!(
        prices,
        [("BTC1", Some("100")), ("BTC2", None)],
        "a quote belongs to one source's entry"
    );
    let empty = build_rows(Some(Scope::Symbols), "", &qctx(&sources, &history, 100));
    assert!(
        empty.rows.first().is_some_and(|row| row.quote.is_some()),
        "an empty query's rows carry quotes too"
    );
}

fn symbol_provider(symbols: &[&str]) -> crate::rows::SearchProvider {
    let rows = symbols
        .iter()
        .map(|symbol| ProviderRow {
            id: String::from(*symbol),
            title: String::from(*symbol),
            hint: String::new(),
            action: RowAction::Symbol(String::from(*symbol)),
        })
        .collect();
    search_provider("scan", "Screener", vec![], 5, ProviderStatus::Ready(rows))
}

#[test]
fn a_providers_symbol_opens_the_entry_the_host_holds() {
    let entries = vec![
        entry_from("other", "BTC"),
        entry_from("pin", "BTC"),
        entry_from("cur", "BTC"),
        entry_from("pin", "ETH"),
        entry_from("other", "XRP"),
        entry_from("pin", "XRP"),
    ];
    let symbol_tabs = three_sources();
    let quotes = vec![quote("cur", "BTC", "100")];
    let providers = vec![symbol_provider(&["BTC", "ETH", "XRP", "SOL"])];
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &symbol_tabs,
        quotes: &quotes,
        search_providers: &providers,
        ..Sources::default()
    };
    let history = History::new();
    let built = build_rows(None, "screen", &qctx(&sources, &history, 100));
    let provider_rows: Vec<_> = built
        .rows
        .iter()
        .filter(|row| row.kind == RowKind::Provider)
        .map(|row| (row.icon, row.action.clone(), row.quote.is_some()))
        .collect();
    let open = |plugin: &str, entry: &str| PaletteAction::OpenCatalogEntry {
        plugin: String::from(plugin),
        entry_id: String::from(entry),
        timeframe: None,
    };
    assert_eq!(
        provider_rows,
        [
            (RowIcon::Symbol, open("cur", "BTC"), true),
            (RowIcon::Symbol, open("pin", "ETH"), false),
            (RowIcon::Symbol, open("pin", "XRP"), false),
            (
                RowIcon::Plugin,
                PaletteAction::OpenSymbol {
                    symbol: String::from("SOL")
                },
                false
            ),
        ],
        "the current source first, then a pin; an unknown symbol waits for the pick"
    );
}

#[test]
fn in_a_tab_a_providers_symbol_opens_only_an_entry_the_tab_shows() {
    let entries = vec![entry_from("cur", "BTC"), entry_from("other", "BTC")];
    let symbol_tabs = three_sources();
    let providers = vec![symbol_provider(&["BTC"])];
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &symbol_tabs,
        search_providers: &providers,
        ..Sources::default()
    };
    let history = History::new();
    let action_on = |tab: &str| {
        build_rows_with(
            Some(Scope::Symbols),
            &SymbolSearch::Source(String::from(tab)),
            "zzz",
            &qctx(&sources, &history, 100),
        )
        .rows
        .into_iter()
        .find(|row| row.kind == RowKind::Provider)
        .map(|row| row.action)
    };
    assert_eq!(
        action_on("other"),
        Some(PaletteAction::OpenCatalogEntry {
            plugin: String::from("other"),
            entry_id: String::from("BTC"),
            timeframe: None,
        }),
        "the tab's own entry, not the current source's"
    );
    assert_eq!(
        action_on("pin"),
        Some(PaletteAction::OpenSymbol {
            symbol: String::from("BTC")
        }),
        "a tab without the symbol leaves it to the catalogs"
    );
}

#[test]
fn on_a_tie_the_current_sources_symbol_comes_first() {
    // `zz` sorts after `aa` by id and install order, so only the current source moves it up.
    let entries = vec![entry_from("aa", "BTC"), entry_from("zz", "BTC")];
    let symbol_tabs = vec![source("aa", true, false), source("zz", false, true)];
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &symbol_tabs,
        ..Sources::default()
    };
    let history = History::new();
    let first = |scope| {
        build_rows(scope, "btc", &qctx(&sources, &history, 100))
            .rows
            .first()
            .map(|row| String::from(row.id.as_str()))
    };
    let current = Some(String::from(RowId::catalog_entry("zz", "BTC").as_str()));
    assert_eq!(first(Some(Scope::Symbols)), current, "in @");
    assert_eq!(first(None), current, "and as Best match outside it");

    let no_current = vec![source("aa", true, false), source("zz", false, false)];
    let sources = Sources {
        symbol_tabs: &no_current,
        ..sources
    };
    let row = build_rows(Some(Scope::Symbols), "btc", &qctx(&sources, &history, 100));
    assert_eq!(
        row.rows.first().map(|row| String::from(row.id.as_str())),
        Some(String::from(RowId::catalog_entry("aa", "BTC").as_str())),
        "without a current source the tie goes by install order and id"
    );
}

#[test]
fn the_charts_symbol_leads_its_source_and_then_other_sources() {
    // The current source and the chart's symbol sort last by row id, so only the context points
    // can put them first.
    let symbol_tabs = vec![source("zed", false, true), source("pin", true, false)];
    let mut file = entry_from("pin", "BTC/USD.csv");
    file.entry.title = String::from("BTC/USD");
    file.entry.kind = EntryKind::File;
    let entries = vec![
        entry_from("zed", "BTC/AUD"),
        entry_from("zed", "BTC/USD"),
        entry_from("pin", "BTC/AUD"),
        entry_from("pin", "BTC/USD"),
        file,
    ];
    let sources = Sources {
        catalog_entries: &entries,
        symbol_tabs: &symbol_tabs,
        chart_symbol: Some("BTC/USD"),
        ..Sources::default()
    };
    let shown = ids(&sources, &SymbolSearch::CurrentAndPinned, "btc");
    let expected = [
        ("zed", "BTC/USD"),
        ("zed", "BTC/AUD"),
        ("pin", "BTC/USD"),
        ("pin", "BTC/AUD"),
        ("pin", "BTC/USD.csv"),
    ]
    .map(|(plugin, id)| String::from(RowId::catalog_entry(plugin, id).as_str()));
    assert_eq!(
        shown.get(..5),
        Some(&expected[..]),
        "the chart's symbol leads within each source, and a file with its title gets no point"
    );
}
