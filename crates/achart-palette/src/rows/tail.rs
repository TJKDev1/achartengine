//! Fixed tail rows: `palette.search` provider groups, Ask rows and trust rows (ADR 0075).
//!
//! Tail rows always appear after the host's main groups and are never eligible to become the
//! default Enter target.

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use achart_abi::catalog::{EntryKind, Problem};
use achart_abi::palette::{
    MAX_QUERY_BYTES, MAX_SEARCH_ROWS, MAX_SYMBOL_BYTES, Row as ProviderRow, RowAction, Scope,
};

use crate::history::RowId;
use crate::policy::is_sensitive_command;
use crate::rank::{AliasContext, MatchCandidate, match_candidate};
use crate::routing::{
    SearchRoute, ask_disclosure, preview_ask_disclosure, route_search_provider, truncate_utf8,
};

use super::build::{ArgumentStringCap, catalog_entry_row, validate_command_args};
use super::{
    AskProvider, CatalogEntry, PaletteAction, PaletteRow, ProviderStatus, RowGroup, RowIcon,
    RowKind, RowOrigin, SearchProvider, Sources, SymbolQuote, SymbolSearch, SymbolSource,
    TrustNotice,
};

struct TailQuery<'a> {
    scope: Option<Scope>,
    body: &'a str,
    aliases: &'a AliasContext,
    /// Which sources the `@` scope's search reaches.
    symbols: &'a SymbolSearch,
    /// Catalog entries and prices the host holds, for a provider's symbol rows.
    entries: &'a [CatalogEntry],
    symbol_tabs: &'a [SymbolSource],
    quotes: &'a [SymbolQuote],
}

/// Appends the fixed tail in deterministic order: search providers, Ask rows, then trust rows.
pub(super) fn append_tail(
    (scope, symbols): (Option<Scope>, &SymbolSearch),
    body: &str,
    sources: &Sources<'_>,
    aliases: &AliasContext,
    out: &mut Vec<PaletteRow>,
) {
    let query = TailQuery {
        scope,
        body,
        aliases,
        symbols,
        entries: sources.catalog_entries,
        symbol_tabs: sources.symbol_tabs,
        quotes: sources.quotes,
    };
    let mut denied_trust: Vec<DeniedTrust> = Vec::new();
    if scope != Some(Scope::Ask) && !body.is_empty() {
        append_search_providers(&query, sources.search_providers, out, &mut denied_trust);
    }
    if scope == Some(Scope::Ask) || (scope.is_none() && !body.is_empty()) {
        append_ask_providers(body, sources, out);
    }
    append_trust_rows(sources.trust_notices, &denied_trust, out);
}

fn append_search_providers(
    query: &TailQuery<'_>,
    providers: &[SearchProvider],
    out: &mut Vec<PaletteRow>,
    denied_trust: &mut Vec<DeniedTrust>,
) {
    let mut ordered: Vec<&SearchProvider> = providers.iter().collect();
    ordered.sort_by(|a, b| {
        a.installed_at
            .cmp(&b.installed_at)
            .then_with(|| a.plugin_id.cmp(&b.plugin_id))
    });
    for provider in ordered {
        append_one_provider(query, provider, out, denied_trust);
    }
}

fn append_one_provider(
    query: &TailQuery<'_>,
    provider: &SearchProvider,
    out: &mut Vec<PaletteRow>,
    denied_trust: &mut Vec<DeniedTrust>,
) {
    let route = route_search_provider(
        &provider.manifest,
        query.scope,
        query.body,
        provider.search_as_you_type,
    );
    match &provider.status {
        ProviderStatus::Ready(rows) => {
            let cap = usize::try_from(MAX_SEARCH_ROWS).unwrap_or(usize::MAX);
            for row in rows.iter().take(cap) {
                if let Some(built) = build_provider_row(provider, row, query) {
                    out.push(built);
                }
            }
        }
        ProviderStatus::Problem {
            problem: Problem::Denied,
            message,
        } => {
            // Only a refusal the host recorded leads to its review; a plugin can claim `Denied`
            // to send the user to the prompt.
            let (reason, review) = match &provider.refused {
                Some(refused) => (format!("Refused: {refused}"), true),
                None if message.is_empty() => (String::from("Not allowed"), false),
                None => (format!("Not allowed · {message}"), false),
            };
            denied_trust.push(DeniedTrust {
                notice: TrustNotice {
                    plugin_id: provider.plugin_id.clone(),
                    plugin_name: provider.name.clone(),
                    bundled: provider.bundled,
                    installed_at: provider.installed_at,
                    reason,
                },
                review,
            });
        }
        ProviderStatus::Problem {
            problem: Problem::Unavailable | Problem::Failed,
            message,
        } => {
            out.push(provider_retry_row(provider, message));
        }
        ProviderStatus::Idle if route == SearchRoute::ManualOnly => {
            out.push(manual_search_row(provider, query.scope, query.body));
        }
        ProviderStatus::Idle | ProviderStatus::Loading => {}
    }
}

fn build_provider_row(
    provider: &SearchProvider,
    row: &ProviderRow,
    query: &TailQuery<'_>,
) -> Option<PaletteRow> {
    if !action_fits_scope(&row.action, query.scope) {
        return None;
    }
    let (action, sensitive) = provider_row_action(provider, &row.action, query)?;
    // A symbol the host already holds an entry for opens that entry, as the user's own symbol
    // row would, with its price. Any other symbol goes to the catalogs only on pick.
    let known = if let PaletteAction::OpenSymbol { symbol } = &action {
        known_entry(symbol, query)
    } else {
        None
    };
    let (icon, quote, action) = match known {
        Some(entry) => {
            let entry_row = catalog_entry_row(entry, None, query.quotes);
            (entry_row.icon, entry_row.quote, entry_row.action)
        }
        None => (RowIcon::Plugin, None, action),
    };
    Some(PaletteRow {
        value: None,
        why: None,
        id: RowId::provider(&provider.plugin_id, &row.id),
        kind: RowKind::Provider,
        icon,
        origin: provider_origin(provider),
        group: RowGroup::Provider {
            plugin_id: provider.plugin_id.clone(),
            plugin_name: provider.name.clone(),
        },
        title: row.title.clone(),
        hint: row.hint.clone(),
        shortcut: None,
        toggled_on: None,
        quote,
        sensitive,
        can_be_default: false,
        action,
    })
}

/// The entry whose symbol is exactly `symbol`, from the current chart's source first, then the
/// pinned ones, then any, each in the order the host passed them, or `None`. In `@` only the
/// sources the search reaches count, so a row never opens an entry its tab hides.
fn known_entry<'a>(symbol: &str, query: &TailQuery<'a>) -> Option<&'a CatalogEntry> {
    let source_rank = |plugin: &str| {
        let source = query
            .symbol_tabs
            .iter()
            .find(|source| source.plugin_id == plugin);
        match source {
            Some(source) if source.current => 0_u8,
            Some(source) if source.pinned => 1,
            Some(_) | None => 2,
        }
    };
    query
        .entries
        .iter()
        .filter(|entry| matches!(&entry.entry.kind, EntryKind::Symbol(own) if own == symbol))
        .filter(|entry| {
            query.scope != Some(Scope::Symbols)
                || query.symbols.reaches(query.symbol_tabs, &entry.plugin_id)
        })
        .min_by_key(|entry| source_rank(&entry.plugin_id))
}

fn provider_row_action(
    provider: &SearchProvider,
    action: &RowAction,
    query: &TailQuery<'_>,
) -> Option<(PaletteAction, bool)> {
    match action {
        RowAction::Command { command, arguments } => {
            let declared = provider.commands.iter().find(|c| c.id == *command)?;
            let sensitive = is_sensitive_command(declared, Some(&provider.manifest));
            if sensitive {
                let candidate = MatchCandidate {
                    title: &declared.title,
                    id: &declared.id,
                    aliases: &declared.aliases,
                    keywords: &[],
                    is_app: false,
                    sensitive: true,
                };
                match_candidate(query.body, &candidate, query.aliases)?;
            }
            let validated =
                validate_command_args(declared, arguments.clone(), ArgumentStringCap::Max64)
                    .ok()?;
            Some((
                PaletteAction::RunPluginCommand {
                    plugin: provider.plugin_id.clone(),
                    command: command.clone(),
                    arguments: validated,
                },
                sensitive,
            ))
        }
        RowAction::Symbol(symbol) => {
            if symbol.is_empty() || symbol.len() > MAX_SYMBOL_BYTES {
                return None;
            }
            Some((
                PaletteAction::OpenSymbol {
                    symbol: symbol.clone(),
                },
                false,
            ))
        }
    }
}

/// Enforces ADR 0075's scope filter for `palette.search` rows: symbol rows in `@`, command rows in
/// `>`, both outside a scope, and none in other scopes.
const fn action_fits_scope(action: &RowAction, scope: Option<Scope>) -> bool {
    match (action, scope) {
        (RowAction::Command { .. } | RowAction::Symbol(_), None)
        | (RowAction::Command { .. }, Some(Scope::Commands))
        | (RowAction::Symbol(_), Some(Scope::Symbols)) => true,
        (
            RowAction::Command { .. },
            Some(Scope::Symbols | Scope::Add | Scope::Settings | Scope::Workspaces | Scope::Ask),
        )
        | (
            RowAction::Symbol(_),
            Some(Scope::Commands | Scope::Add | Scope::Settings | Scope::Workspaces | Scope::Ask),
        ) => false,
    }
}

fn manual_search_row(provider: &SearchProvider, scope: Option<Scope>, body: &str) -> PaletteRow {
    let query = String::from(truncate_utf8(body, MAX_QUERY_BYTES));
    PaletteRow {
        value: None,
        why: None,
        id: RowId::provider_search(&provider.plugin_id),
        kind: RowKind::ProviderSearch,
        icon: RowIcon::Plugin,
        origin: provider_origin(provider),
        group: RowGroup::Provider {
            plugin_id: provider.plugin_id.clone(),
            plugin_name: provider.name.clone(),
        },
        title: format!("Search {}", provider.name),
        hint: String::from("Send current query once"),
        shortcut: None,
        toggled_on: None,
        quote: None,
        sensitive: false,
        can_be_default: false,
        action: PaletteAction::SearchProviderOnce {
            plugin: provider.plugin_id.clone(),
            query,
            scope,
        },
    }
}

fn provider_retry_row(provider: &SearchProvider, message: &str) -> PaletteRow {
    let hint = if message.is_empty() {
        String::from("Retry")
    } else {
        format!("{message} · Retry")
    };
    PaletteRow {
        value: None,
        why: None,
        id: RowId::provider_status(&provider.plugin_id),
        kind: RowKind::ProviderProblem,
        icon: RowIcon::Warning,
        origin: provider_origin(provider),
        group: RowGroup::Provider {
            plugin_id: provider.plugin_id.clone(),
            plugin_name: provider.name.clone(),
        },
        title: format!("{} unavailable", provider.name),
        hint,
        shortcut: None,
        toggled_on: None,
        quote: None,
        sensitive: false,
        can_be_default: false,
        action: PaletteAction::RetryProvider {
            plugin: provider.plugin_id.clone(),
        },
    }
}

fn provider_origin(provider: &SearchProvider) -> RowOrigin {
    RowOrigin::Plugin {
        id: provider.plugin_id.clone(),
        name: provider.name.clone(),
        bundled: provider.bundled,
        installed_at: provider.installed_at,
    }
}

fn append_ask_providers(body: &str, sources: &Sources<'_>, out: &mut Vec<PaletteRow>) {
    let mut ordered: Vec<&AskProvider> = sources.ask_providers.iter().collect();
    ordered.sort_by(|a, b| {
        a.installed_at
            .cmp(&b.installed_at)
            .then_with(|| a.plugin_id.cmp(&b.plugin_id))
    });
    for provider in ordered {
        let disclosure = ask_disclosure(preview_ask_disclosure(
            &provider.name,
            &provider.manifest,
            provider.sharing,
            body,
            sources.chart_snapshot,
        ));
        let title = if body.is_empty() {
            format!("Ask {}", provider.name)
        } else {
            format!("Ask {}: {body}", provider.name)
        };
        out.push(PaletteRow {
            value: None,
            why: None,
            id: RowId::ask(&provider.plugin_id),
            kind: RowKind::Ask,
            icon: RowIcon::Ask,
            origin: RowOrigin::Plugin {
                id: provider.plugin_id.clone(),
                name: provider.name.clone(),
                bundled: provider.bundled,
                installed_at: provider.installed_at,
            },
            group: RowGroup::Ask,
            title,
            hint: disclosure,
            shortcut: None,
            toggled_on: None,
            quote: None,
            sensitive: false,
            can_be_default: false,
            action: PaletteAction::SubmitAsk {
                plugin: provider.plugin_id.clone(),
                question: String::from(body),
            },
        });
    }
}

/// A provider's `Denied` answer as a trust row, and whether the row offers the host's review.
struct DeniedTrust {
    notice: TrustNotice,
    review: bool,
}

fn append_trust_rows(
    host_notices: &[TrustNotice],
    denied_notices: &[DeniedTrust],
    out: &mut Vec<PaletteRow>,
) {
    let mut combined: Vec<(&TrustNotice, bool)> = host_notices
        .iter()
        .map(|notice| (notice, true))
        .chain(
            denied_notices
                .iter()
                .map(|denied| (&denied.notice, denied.review)),
        )
        .collect();
    combined.sort_by(|(a, _), (b, _)| {
        a.installed_at
            .cmp(&b.installed_at)
            .then_with(|| a.plugin_id.cmp(&b.plugin_id))
    });
    let mut seen = BTreeSet::new();
    for (notice, review) in combined {
        if !seen.insert(notice.plugin_id.as_str()) {
            continue;
        }
        let action = if notice.bundled || !review {
            PaletteAction::NoOp
        } else {
            PaletteAction::ReviewPlugin {
                plugin: notice.plugin_id.clone(),
            }
        };
        let hint = if notice.bundled {
            format!("{} · bundled", notice.reason)
        } else if review {
            format!("{} · Review permissions", notice.reason)
        } else {
            notice.reason.clone()
        };
        out.push(PaletteRow {
            value: None,
            why: None,
            id: RowId::trust(&notice.plugin_id),
            kind: RowKind::Trust,
            icon: RowIcon::Trust,
            origin: RowOrigin::Plugin {
                id: notice.plugin_id.clone(),
                name: notice.plugin_name.clone(),
                bundled: notice.bundled,
                installed_at: notice.installed_at,
            },
            group: RowGroup::Trust,
            title: notice.plugin_name.clone(),
            hint,
            shortcut: None,
            toggled_on: None,
            quote: None,
            sensitive: false,
            can_be_default: false,
            action,
        });
    }
}
