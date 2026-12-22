//! Matching, ranking and assembling main-section and Recent palette rows.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::SettingsCodec as _;
use achart_abi::catalog::EntryKind;
use achart_abi::palette::{MAX_ARGUMENT_STR_BYTES, MAX_ARGUMENTS_BYTES, PanePlace, Scope};
use achart_abi::settings_schema::{Field, FieldKind};
use achart_core::{NodeId, Setting, Settings, Timestamp};

use crate::history::{History, RowId};
use crate::policy::is_sensitive_command;
use crate::query::{
    IntentAction, IntentContext, IntentRow, ParsedAdd, check_add_inputs, format_setting_value,
    parse_add_inputs_for, parse_add_inputs_over, parse_command_arguments,
    parse_setting_query_scored, parse_symbol_timeframe, split_words,
};
use crate::rank::{
    AliasContext, InstallOrder, MatchCandidate, MatchScore, MatchTier, RankKey, better_score,
    has_word_starting, match_candidate, match_name_before_value, match_text, matched_alias,
};
use crate::routing::shows_sent_to_banner;
use crate::scope::scope_label;

use super::tail::append_tail;
use super::{
    AddPlugin, AppCommand, BuiltRows, CatalogEntry, CommandOwner, InputAlias, PaletteAction,
    PaletteRow, PaletteSetting, PluginCommand, QueryContext, RowGroup, RowIcon, RowKind, RowOrigin,
    RowValue, SettingTarget, Sources, SymbolQuote, SymbolSearch, SymbolSource, Workspace,
};

/// Builds the full ordered row list, default Enter target and `"Sent to"` disclosures for `scope`
/// and `query`, with the `@` scope reaching the current source and the pins.
#[must_use]
pub fn build_rows(scope: Option<Scope>, query: &str, ctx: &QueryContext<'_>) -> BuiltRows {
    build_rows_with(scope, &SymbolSearch::CurrentAndPinned, query, ctx)
}

/// As [`build_rows`], with `symbols` picking which sources' entries the `@` scope shows.
#[must_use]
pub fn build_rows_with(
    scope: Option<Scope>,
    symbols: &SymbolSearch,
    query: &str,
    ctx: &QueryContext<'_>,
) -> BuiltRows {
    let body = query.trim();
    let sent_to = collect_sent_to(ctx.sources, scope);
    let aliases = if body.is_empty() {
        AliasContext::new()
    } else {
        build_alias_context(ctx.sources)
    };
    if scope.is_none() && body == "?" {
        // `?` lists the scopes alone, and none is the default: the user picks one.
        return BuiltRows {
            rows: help_rows(),
            default_enter: None,
            sent_to,
        };
    }
    let mut rows = Vec::new();
    let mut default_enter = None;
    if body.is_empty() {
        append_empty_query_rows(scope, symbols, ctx, &mut rows);
    } else if scope != Some(Scope::Ask) {
        let default_id = append_matched_rows((scope, symbols), body, ctx, &aliases, &mut rows);
        default_enter = default_id
            .and_then(|id| rows.iter().position(|row| row.id == id))
            .map(|index| {
                // A scope's rows are one kind already, so its list stays one group.
                if scope.is_none() {
                    lead_with_best_match(&mut rows, index)
                } else {
                    index
                }
            });
    }
    if scope.is_none() && body.eq_ignore_ascii_case("help") {
        // `help` may also name an entry, such as a Help command, so the scopes follow what
        // matched, above the tail, and the default stays the best match.
        rows.extend(help_rows());
    }
    append_tail((scope, symbols), body, ctx.sources, &aliases, &mut rows);
    BuiltRows {
        rows,
        default_enter,
        sent_to,
    }
}

/// One row for each scope, for `?` or `help` (the palette mock's SPEC §2), in prefix order, its prefix shown as a key at the row's end.
fn help_rows() -> Vec<PaletteRow> {
    Scope::ALL
        .into_iter()
        .map(|scope| {
            let (icon, hint) = match scope {
                Scope::Commands => (RowIcon::Command, "Run a command"),
                Scope::Symbols => (RowIcon::Symbol, "Open a symbol"),
                Scope::Add => (RowIcon::Add, "Add to the chart"),
                Scope::Settings => (RowIcon::Setting, "Change a setting"),
                Scope::Workspaces => (RowIcon::Workspace, "Open a workspace"),
                Scope::Ask => (RowIcon::Ask, "Ask a question"),
            };
            PaletteRow {
                why: None,
                id: RowId::scope(scope),
                kind: RowKind::Scope,
                icon,
                origin: RowOrigin::App,
                group: RowGroup::Scopes,
                title: String::from(scope_label(scope)),
                hint: String::from(hint),
                shortcut: Some(String::from(scope.prefix())),
                toggled_on: None,
                quote: None,
                value: None,
                sensitive: false,
                can_be_default: false,
                action: PaletteAction::UseScope { scope },
            }
        })
        .collect()
}

/// Moves the default row at `index` to the top under Best match and returns its new index, 0.
/// A row already in Best match, an intent, stays where it is. With no intent the top-ranked
/// row is the best match (the palette mock's SPEC §3).
fn lead_with_best_match(rows: &mut Vec<PaletteRow>, index: usize) -> usize {
    if rows
        .get(index)
        .is_some_and(|row| row.group == RowGroup::BestMatch)
    {
        return index;
    }
    let mut row = rows.remove(index);
    row.group = RowGroup::BestMatch;
    rows.insert(0, row);
    0
}

fn collect_sent_to(sources: &Sources<'_>, scope: Option<Scope>) -> Vec<(String, String)> {
    let mut providers: Vec<(&str, &str, Timestamp)> = sources
        .search_providers
        .iter()
        .filter(|provider| {
            shows_sent_to_banner(&provider.manifest, scope, provider.search_as_you_type)
        })
        .map(|provider| {
            (
                provider.plugin_id.as_str(),
                provider.name.as_str(),
                provider.installed_at,
            )
        })
        .collect();
    providers.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| a.0.cmp(b.0)));
    providers
        .into_iter()
        .map(|(id, name, _)| (String::from(id), String::from(name)))
        .collect()
}

fn append_empty_query_rows(
    scope: Option<Scope>,
    symbols: &SymbolSearch,
    ctx: &QueryContext<'_>,
    out: &mut Vec<PaletteRow>,
) {
    match scope {
        None => append_recent_rows(ctx, out),
        Some(Scope::Commands) => append_all_commands(ctx, out),
        Some(Scope::Symbols) => append_all_symbols(symbols, ctx, out),
        Some(Scope::Add) => append_all_add_plugins(ctx, out),
        Some(Scope::Settings) => append_all_settings(ctx, out),
        Some(Scope::Workspaces) => append_all_workspaces(ctx, out),
        Some(Scope::Ask) => {}
    }
}

fn append_recent_rows(ctx: &QueryContext<'_>, out: &mut Vec<PaletteRow>) {
    if !ctx.history.is_enabled() {
        return;
    }
    let mut scored: Vec<(u64, Timestamp, InstallOrder, PaletteRow)> = Vec::new();
    for entry in ctx.history.entries() {
        let Some((order, mut row)) = resolve_recent_row(&entry.id, ctx) else {
            continue;
        };
        if row.sensitive {
            continue;
        }
        row.group = RowGroup::Recent;
        row.can_be_default = false;
        let frecency = ctx.history.frecency(&entry.id, ctx.now);
        scored.push((frecency, entry.last_used, order, row));
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.id.cmp(&b.3.id))
    });
    out.extend(scored.into_iter().map(|(_, _, _, row)| row));
}

fn resolve_recent_row(id: &RowId, ctx: &QueryContext<'_>) -> Option<(InstallOrder, PaletteRow)> {
    let sources = ctx.sources;
    if let Some(cmd) = sources
        .app_commands
        .iter()
        .find(|c| RowId::app_command(&c.command.id) == *id)
    {
        return Some((InstallOrder::App, app_command_row(cmd, None)));
    }
    if let Some(cmd) = sources
        .plugin_commands
        .iter()
        .find(|c| RowId::plugin_command(&c.plugin_id, &c.command.id) == *id)
    {
        return Some((
            plugin_order(cmd.installed_at, &cmd.plugin_id),
            plugin_command_row(cmd, None),
        ));
    }
    if let Some(entry) = sources
        .catalog_entries
        .iter()
        .find(|e| RowId::catalog_entry(&e.plugin_id, &e.entry.id) == *id)
    {
        return Some((
            plugin_order(entry.installed_at, &entry.plugin_id),
            catalog_entry_row(entry, None, sources.quotes),
        ));
    }
    if let Some(plugin) = sources
        .add_plugins
        .iter()
        .find(|p| RowId::add_plugin(&p.plugin_id) == *id)
    {
        return Some((
            plugin_order(plugin.installed_at, &plugin.plugin_id),
            add_plugin_row(plugin, None),
        ));
    }
    if let Some(setting) = sources.settings.iter().find(|s| setting_row_id(s) == *id) {
        let (origin, order) = setting_origin_and_order(setting, sources);
        return Some((order, setting_row(setting, None, origin)));
    }
    sources
        .workspaces
        .iter()
        .find(|w| RowId::workspace(&w.folder) == *id)
        .map(|ws| (InstallOrder::App, workspace_row(ws, ctx)))
}

fn append_all_commands(ctx: &QueryContext<'_>, out: &mut Vec<PaletteRow>) {
    let mut ranked: Vec<(u64, InstallOrder, PaletteRow)> = Vec::new();
    for cmd in ctx.sources.app_commands {
        if cmd.command.flags.sensitive {
            continue;
        }
        let mut row = app_command_row(cmd, None);
        row.can_be_default = false;
        let frecency = ctx.history.frecency(&row.id, ctx.now);
        ranked.push((frecency, InstallOrder::App, row));
    }
    for cmd in ctx.sources.plugin_commands {
        if is_sensitive_command(&cmd.command, Some(&cmd.manifest)) {
            continue;
        }
        let mut row = plugin_command_row(cmd, None);
        row.can_be_default = false;
        let frecency = ctx.history.frecency(&row.id, ctx.now);
        ranked.push((
            frecency,
            plugin_order(cmd.installed_at, &cmd.plugin_id),
            row,
        ));
    }
    sort_unmatched_and_push(ranked, out);
}

fn append_all_symbols(symbols: &SymbolSearch, ctx: &QueryContext<'_>, out: &mut Vec<PaletteRow>) {
    let ranked = ctx
        .sources
        .catalog_entries
        .iter()
        .filter(|entry| symbols.reaches(ctx.sources.symbol_tabs, &entry.plugin_id))
        .map(|entry| {
            let mut row = catalog_entry_row(entry, None, ctx.sources.quotes);
            row.can_be_default = false;
            let frecency = ctx.history.frecency(&row.id, ctx.now);
            (
                frecency,
                plugin_order(entry.installed_at, &entry.plugin_id),
                row,
            )
        })
        .collect();
    sort_unmatched_and_push(ranked, out);
}

fn append_all_add_plugins(ctx: &QueryContext<'_>, out: &mut Vec<PaletteRow>) {
    let ranked = ctx
        .sources
        .add_plugins
        .iter()
        .map(|plugin| {
            let mut row = add_plugin_row(plugin, None);
            row.can_be_default = false;
            let frecency = ctx.history.frecency(&row.id, ctx.now);
            (
                frecency,
                plugin_order(plugin.installed_at, &plugin.plugin_id),
                row,
            )
        })
        .collect();
    sort_unmatched_and_push(ranked, out);
}

fn append_all_settings(ctx: &QueryContext<'_>, out: &mut Vec<PaletteRow>) {
    let ranked = ctx
        .sources
        .settings
        .iter()
        .map(|setting| {
            let (origin, order) = setting_origin_and_order(setting, ctx.sources);
            let mut row = setting_row(setting, None, origin);
            row.can_be_default = false;
            let frecency = ctx.history.frecency(&row.id, ctx.now);
            (frecency, order, row)
        })
        .collect();
    sort_unmatched_and_push(ranked, out);
}

fn append_all_workspaces(ctx: &QueryContext<'_>, out: &mut Vec<PaletteRow>) {
    let ranked = ctx
        .sources
        .workspaces
        .iter()
        .map(|ws| {
            let mut row = workspace_row(ws, ctx);
            row.can_be_default = false;
            let frecency = ctx.history.frecency(&row.id, ctx.now);
            (frecency, InstallOrder::App, row)
        })
        .collect();
    sort_unmatched_and_push(ranked, out);
}

fn sort_unmatched_and_push(
    mut ranked: Vec<(u64, InstallOrder, PaletteRow)>,
    out: &mut Vec<PaletteRow>,
) {
    ranked.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.id.cmp(&b.2.id))
    });
    out.extend(ranked.into_iter().map(|(_, _, row)| row));
}

fn append_matched_rows(
    (scope, symbols): (Option<Scope>, &SymbolSearch),
    body: &str,
    ctx: &QueryContext<'_>,
    aliases: &AliasContext,
    out: &mut Vec<PaletteRow>,
) -> Option<RowId> {
    append_intents(scope, body, ctx, aliases, out);
    let top_intent = out
        .iter()
        .find(|row| row.can_be_default)
        .map(|row| row.id.clone());
    let mut scored: Vec<(RankKey, PaletteRow)> = Vec::new();
    let include = |target: Scope| scope.is_none() || scope == Some(target);
    if include(Scope::Commands) {
        match_commands(body, ctx, aliases, &mut scored);
    }
    if include(Scope::Symbols) {
        // In `@` a symbol comes from the sources the search reaches; outside it, from every
        // entry the host holds: the local index and the catalogs with no network.
        let reached = |plugin: &str| {
            scope != Some(Scope::Symbols) || symbols.reaches(ctx.sources.symbol_tabs, plugin)
        };
        let mut symbol_rows = Vec::new();
        match_symbols(body, ctx, reached, &mut symbol_rows);
        // `out` holds only the intents so far. A symbol row that opens what an intent opens, at
        // the same timeframe, would repeat it.
        symbol_rows.retain(|(_, row)| !out.iter().any(|intent| intent.action == row.action));
        scored.append(&mut symbol_rows);
    }
    if include(Scope::Add) {
        match_add_plugins(body, ctx, aliases, &mut scored);
    }
    if include(Scope::Settings) {
        match_settings(body, ctx, aliases, &mut scored);
    }
    if include(Scope::Workspaces) {
        match_workspaces(body, ctx, &mut scored);
    }
    scored.sort_by(|a, b| a.0.cmp(&b.0));
    let default_id = top_intent.or_else(|| {
        scored
            .iter()
            .find(|(_, row)| row.can_be_default)
            .map(|(_, row)| row.id.clone())
    });
    push_grouped_rows(scored, out);
    if scope == Some(Scope::Symbols) {
        append_all_sources_row(symbols, ctx.sources.symbol_tabs, out);
    }
    default_id
}

/// Appends "All sources" after the `@` scope's symbols when the search reaches only the current
/// source and the pins and another source exists. It is never the row Enter runs.
fn append_all_sources_row(
    symbols: &SymbolSearch,
    sources: &[SymbolSource],
    out: &mut Vec<PaletteRow>,
) {
    if *symbols != SymbolSearch::CurrentAndPinned
        || sources
            .iter()
            .all(|source| symbols.reaches(sources, &source.plugin_id))
    {
        return;
    }
    out.push(PaletteRow {
        why: None,
        id: RowId::all_sources(),
        kind: RowKind::AllSources,
        icon: RowIcon::Search,
        origin: RowOrigin::App,
        group: RowGroup::Symbols,
        title: String::from("All sources"),
        hint: String::new(),
        shortcut: None,
        toggled_on: None,
        quote: None,
        value: None,
        sensitive: false,
        can_be_default: false,
        action: PaletteAction::SearchAllSources,
    });
}

/// Groups already-sorted rows by [`RowGroup`], ordering groups by each group's best [`RankKey`]
/// so the global #1 row stays at index 0 while every group heading renders at most once.
fn push_grouped_rows(scored: Vec<(RankKey, PaletteRow)>, out: &mut Vec<PaletteRow>) {
    let mut groups: Vec<(RowGroup, Vec<PaletteRow>)> = Vec::new();
    for (_, row) in scored {
        if let Some((_, bucket)) = groups.iter_mut().find(|(group, _)| *group == row.group) {
            bucket.push(row);
        } else {
            let group = row.group.clone();
            groups.push((group, vec![row]));
        }
    }
    for (_, bucket) in groups {
        out.extend(bucket);
    }
}

fn append_intents(
    scope: Option<Scope>,
    body: &str,
    ctx: &QueryContext<'_>,
    aliases: &AliasContext,
    out: &mut Vec<PaletteRow>,
) {
    let intent_ctx = IntentContext {
        scope,
        query: body,
        chart_symbol: ctx.sources.chart_symbol,
        chart_timeframe: ctx.sources.chart_timeframe,
    };
    for intent in ctx.intents.parse(intent_ctx) {
        if let Some(row) = validate_intent(intent, body, ctx.sources, aliases) {
            out.push(row);
        }
    }
}

/// What an intent's checked action runs, and what its row shows besides the intent's own text.
struct CheckedIntent {
    action: PaletteAction,
    shortcut: Option<String>,
    sensitive: bool,
    icon: RowIcon,
    origin: RowOrigin,
    quote: Option<SymbolQuote>,
}

impl CheckedIntent {
    const fn plain(action: PaletteAction) -> Self {
        Self {
            action,
            shortcut: None,
            sensitive: false,
            icon: RowIcon::Intent,
            origin: RowOrigin::App,
            quote: None,
        }
    }
}

/// Turns `intent` into a Best match row if its action passes the checks a row of that kind
/// passes when the user picks it, or `None` if it fails any (ADR 0075's amendment for #711).
fn validate_intent(
    intent: IntentRow,
    body: &str,
    sources: &Sources<'_>,
    aliases: &AliasContext,
) -> Option<PaletteRow> {
    if intent.id.is_empty() || intent.title.is_empty() {
        return None;
    }
    let checked = match intent.action {
        IntentAction::RunAppCommand { command, arguments } => {
            check_intent_command(command, arguments, body, sources.app_commands, aliases)?
        }
        IntentAction::OpenSymbol {
            plugin,
            entry_id,
            timeframe,
        } => check_intent_symbol(&plugin, &entry_id, timeframe.as_deref(), sources)?,
        IntentAction::OpenWorkspace { folder } => {
            sources.workspaces.iter().find(|ws| ws.folder == folder)?;
            CheckedIntent::plain(PaletteAction::OpenWorkspace { folder })
        }
        IntentAction::AddPlugin {
            plugin,
            inputs,
            place,
        } => {
            let target = sources
                .add_plugins
                .iter()
                .find(|candidate| candidate.plugin_id == plugin)?;
            let inputs = check_add_inputs(&target.schema, inputs, &plugin)?;
            CheckedIntent::plain(PaletteAction::AddPlugin {
                plugin,
                inputs,
                place,
            })
        }
        IntentAction::SetSetting { node, field, value } => {
            CheckedIntent::plain(check_intent_setting(node, field, value, sources.settings)?)
        }
    };
    Some(PaletteRow {
        value: None,
        why: None,
        id: RowId::intent(&intent.id),
        kind: RowKind::Intent,
        icon: checked.icon,
        origin: checked.origin,
        group: RowGroup::BestMatch,
        title: intent.title,
        hint: intent.hint,
        shortcut: checked.shortcut,
        toggled_on: None,
        quote: checked.quote,
        sensitive: checked.sensitive,
        can_be_default: !checked.sensitive,
        action: checked.action,
    })
}

/// Checks an intent that runs an app command: the command must be registered, a sensitive one
/// must match `body` as a typed command would, and the arguments must pass its schema.
fn check_intent_command(
    command: String,
    arguments: Option<Settings>,
    body: &str,
    app_commands: &[AppCommand],
    aliases: &AliasContext,
) -> Option<CheckedIntent> {
    let target = app_commands
        .iter()
        .find(|entry| entry.command.id == command)?;
    let cmd = &target.command;
    if cmd.flags.sensitive {
        let candidate = MatchCandidate {
            title: &cmd.title,
            id: &cmd.id,
            aliases: &cmd.aliases,
            keywords: &[],
            is_app: true,
            sensitive: true,
        };
        match_candidate(body, &candidate, aliases)?;
    }
    let arguments = validate_command_args(cmd, arguments, ArgumentStringCap::Unbounded).ok()?;
    Some(CheckedIntent {
        shortcut: target.shortcut.clone(),
        sensitive: cmd.flags.sensitive,
        ..CheckedIntent::plain(PaletteAction::RunAppCommand { command, arguments })
    })
}

/// Checks an intent that opens a catalog entry: the entry must be in `sources`, and a timeframe
/// must be one it lists, named exactly as a chart names it. The intent's row then shows the
/// entry's price and source, because it stands in for the entry's own row.
fn check_intent_symbol(
    plugin: &str,
    entry_id: &str,
    timeframe: Option<&str>,
    sources: &Sources<'_>,
) -> Option<CheckedIntent> {
    let entry = sources
        .catalog_entries
        .iter()
        .find(|entry| entry.plugin_id == plugin && entry.entry.id == entry_id)?;
    let timeframe = match timeframe {
        None => None,
        Some(name) => Some(
            entry
                .entry
                .timeframes
                .iter()
                .position(|tf| tf.chart_timeframe() == name)?,
        ),
    };
    let row = catalog_entry_row(entry, timeframe, sources.quotes);
    Some(CheckedIntent {
        icon: row.icon,
        origin: row.origin,
        quote: row.quote,
        ..CheckedIntent::plain(row.action)
    })
}

/// Checks an intent that sets a setting: the setting must be in `settings` for that app or node,
/// and the value must pass its field's check.
fn check_intent_setting(
    node: Option<NodeId>,
    field: String,
    value: Setting,
    settings: &[PaletteSetting],
) -> Option<PaletteAction> {
    let setting = settings.iter().find(|setting| {
        setting.field.name == field
            && match (&setting.target, node) {
                (SettingTarget::App, None) => true,
                (SettingTarget::Node { node: target, .. }, Some(node)) => *target == node,
                // An intent sets an app or a node setting, never a series' or your defaults.
                (SettingTarget::App, Some(_))
                | (SettingTarget::Node { .. }, None)
                | (SettingTarget::Series { .. } | SettingTarget::Defaults { .. }, _) => false,
            }
    })?;
    let plugin = match &setting.target {
        SettingTarget::App => None,
        SettingTarget::Node { plugin_id, .. }
        | SettingTarget::Series { plugin_id, .. }
        | SettingTarget::Defaults { plugin_id, .. } => Some(plugin_id.as_str()),
    };
    setting.field.check_for(Some(&value), plugin).ok()?;
    Some(match node {
        None => PaletteAction::SetAppSetting { field, value },
        Some(node) => PaletteAction::SetNodeSetting { node, field, value },
    })
}

/// Whether each key and string value inside command arguments is capped at
/// [`MAX_ARGUMENT_STR_BYTES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ArgumentStringCap {
    /// No per-string cap beyond [`MAX_ARGUMENTS_BYTES`] (used for app intents).
    Unbounded,
    /// Every key and string value is at most [`MAX_ARGUMENT_STR_BYTES`] (used for search providers).
    Max64,
}

pub(super) fn validate_command_args(
    command: &achart_abi::commands::Command,
    arguments: Option<Settings>,
    string_cap: ArgumentStringCap,
) -> Result<Option<Settings>, ()> {
    match (&command.parameters, arguments) {
        (None, Some(_)) => Err(()),
        (None | Some(_), None) => Ok(None),
        (Some(schema), Some(args)) => {
            let filled = schema.fill_defaults(args);
            schema.check(&filled).ok().ok_or(())?;
            let encoded = filled.encode().ok().ok_or(())?;
            if encoded.len() > MAX_ARGUMENTS_BYTES {
                return Err(());
            }
            if string_cap == ArgumentStringCap::Max64 && !argument_strings_fit(&filled) {
                return Err(());
            }
            Ok(Some(filled))
        }
    }
}

fn argument_strings_fit(settings: &Settings) -> bool {
    settings.iter().all(|(key, value)| {
        if key.len() > MAX_ARGUMENT_STR_BYTES {
            return false;
        }
        match value {
            Setting::Str(text) => text.len() <= MAX_ARGUMENT_STR_BYTES,
            Setting::Bool(_) | Setting::Int(_) | Setting::F64(_) => true,
        }
    })
}

fn build_alias_context(sources: &Sources<'_>) -> AliasContext {
    let mut aliases = AliasContext::new();
    for cmd in sources.app_commands {
        aliases.register_entry_name(&cmd.command.title);
        aliases.register_entry_name(&cmd.command.id);
    }
    for cmd in sources.plugin_commands {
        aliases.register_entry_name(&cmd.command.title);
        aliases.register_entry_name(&cmd.command.id);
    }
    for plugin in sources.add_plugins {
        aliases.register_entry_name(&plugin.name);
        aliases.register_entry_name(&plugin.plugin_id);
    }
    for setting in sources.settings {
        aliases.register_entry_name(&setting.field.label);
        aliases.register_entry_name(&setting.field.name);
    }
    for ws in sources.workspaces {
        aliases.register_entry_name(&ws.name);
    }
    for entry in sources.catalog_entries {
        aliases.register_entry_name(&entry.entry.title);
        if let EntryKind::Symbol(symbol) = &entry.entry.kind {
            aliases.register_symbol(symbol);
            let without_exchange = symbol
                .split_once(':')
                .map_or(symbol.as_str(), |(_, pair)| pair);
            aliases.register_symbol(without_exchange);
            if let Some((base, _)) = without_exchange.split_once(['/', '-']) {
                aliases.register_symbol(base);
            }
        }
    }
    aliases
}

fn match_commands(
    body: &str,
    ctx: &QueryContext<'_>,
    aliases: &AliasContext,
    out: &mut Vec<(RankKey, PaletteRow)>,
) {
    let words = split_words(body);
    for cmd in ctx.sources.app_commands {
        let candidate = MatchCandidate {
            title: &cmd.command.title,
            id: &cmd.command.id,
            aliases: &cmd.command.aliases,
            keywords: &cmd.command.keywords,
            is_app: true,
            sensitive: cmd.command.flags.sensitive,
        };
        if let Some((score, args)) = match_command_or_args(
            body,
            &words,
            &candidate,
            cmd.command.parameters.as_ref(),
            aliases,
        ) {
            let mut row = app_command_row(cmd, args);
            row.why = why_for(body, &candidate, aliases, &row);
            let frecency = frecency_for(&row, ctx.history, ctx.now);
            out.push((rank_key(score, frecency, InstallOrder::App, &row.id), row));
        }
    }
    for cmd in ctx.sources.plugin_commands {
        let sensitive = is_sensitive_command(&cmd.command, Some(&cmd.manifest));
        let candidate = MatchCandidate {
            title: &cmd.command.title,
            id: &cmd.command.id,
            aliases: &cmd.command.aliases,
            keywords: &cmd.command.keywords,
            is_app: false,
            sensitive,
        };
        if let Some((score, args)) = match_command_or_args(
            body,
            &words,
            &candidate,
            cmd.command.parameters.as_ref(),
            aliases,
        ) {
            let mut row = plugin_command_row(cmd, args);
            row.why = why_for(body, &candidate, aliases, &row);
            let frecency = frecency_for(&row, ctx.history, ctx.now);
            let order = plugin_order(cmd.installed_at, &cmd.plugin_id);
            out.push((rank_key(score, frecency, order, &row.id), row));
        }
    }
}

/// The alias that found `row`, for its why badge, unless the row's title or hint already says
/// why: has a word starting with the alias, as the palette mock's SPEC §1 has it, or with
/// what was typed. A query with values after the name, such as `ma 20`, finds the alias in
/// its leading words.
fn why_for(
    body: &str,
    candidate: &MatchCandidate<'_>,
    aliases: &AliasContext,
    row: &PaletteRow,
) -> Option<String> {
    let words = split_words(body);
    let (name, alias) = core::iter::once(String::from(body.trim()))
        .chain(
            (1..words.len())
                .rev()
                .filter_map(|split| words.get(..split).map(|head| head.join(" "))),
        )
        .find_map(|name| matched_alias(&name, candidate, aliases).map(|alias| (name, alias)))?;
    let (title, hint) = (row.title.to_lowercase(), row.hint.to_lowercase());
    let says = |text: &str| has_word_starting(&title, text) || has_word_starting(&hint, text);
    let shown = !says(&alias.to_lowercase()) && !says(&name.to_lowercase());
    shown.then(|| String::from(alias))
}

fn match_command_or_args(
    body: &str,
    words: &[String],
    candidate: &MatchCandidate<'_>,
    parameters: Option<&achart_abi::settings_schema::SettingsSchema>,
    aliases: &AliasContext,
) -> Option<(MatchScore, Option<Settings>)> {
    let bare = match_candidate(body, candidate, aliases);
    let parsed =
        parameters.and_then(|schema| match_command_with_args(words, candidate, schema, aliases));
    pick_better_match(bare, parsed)
}

fn match_command_with_args(
    words: &[String],
    candidate: &MatchCandidate<'_>,
    schema: &achart_abi::settings_schema::SettingsSchema,
    aliases: &AliasContext,
) -> Option<(MatchScore, Settings)> {
    let mut best: Option<(MatchScore, Settings)> = None;
    for split in (1..words.len()).rev() {
        let (head, tail) = words.split_at_checked(split)?;
        let name_query = head.join(" ");
        let Some(score) = match_candidate(&name_query, candidate, aliases) else {
            continue;
        };
        if best.as_ref().is_some_and(|(cur, _)| score >= *cur) {
            continue;
        }
        if let Some(args) = parse_command_arguments(schema, tail) {
            best = Some((score, args));
        }
    }
    best
}

fn pick_better_match<T>(
    bare: Option<MatchScore>,
    parsed: Option<(MatchScore, T)>,
) -> Option<(MatchScore, Option<T>)> {
    match (bare, parsed) {
        (Some(bare_score), Some((parsed_score, value))) => {
            if better_score(Some(bare_score), Some(parsed_score)) == Some(parsed_score)
                && parsed_score != bare_score
            {
                Some((parsed_score, Some(value)))
            } else {
                Some((bare_score, None))
            }
        }
        (Some(bare_score), None) => Some((bare_score, None)),
        (None, Some((parsed_score, value))) => Some((parsed_score, Some(value))),
        (None, None) => None,
    }
}

fn match_symbols(
    body: &str,
    ctx: &QueryContext<'_>,
    reached: impl Fn(&str) -> bool,
    out: &mut Vec<(RankKey, PaletteRow)>,
) {
    for entry in ctx
        .sources
        .catalog_entries
        .iter()
        .filter(|entry| reached(&entry.plugin_id))
    {
        let Some((sym_query, tf_index)) = parse_symbol_timeframe(&entry.entry, body) else {
            // Fall back to direct full-text match on title/detail when there's no timeframe split.
            if let Some(score) = match_catalog_text(body, entry) {
                push_symbol_row(entry, None, score, ctx, out);
            }
            continue;
        };
        if let Some(score) = match_catalog_text(&sym_query, entry) {
            push_symbol_row(entry, tf_index, score, ctx, out);
        }
    }
}

fn match_catalog_text(query: &str, entry: &CatalogEntry) -> Option<MatchScore> {
    let mut best = match_text(query, &entry.entry.title);
    if let EntryKind::Symbol(symbol) = &entry.entry.kind {
        best = better_score(best, match_text(query, symbol));
    }
    best = better_score(best, match_text(query, &entry.entry.id));
    if best.is_none() && !entry.entry.detail.is_empty() {
        best = match_text(query, &entry.entry.detail).map(|score| MatchScore {
            tier: MatchTier::Keyword,
            sub_rank: score.sub_rank,
        });
    }
    best
}

fn push_symbol_row(
    entry: &CatalogEntry,
    timeframe: Option<usize>,
    score: MatchScore,
    ctx: &QueryContext<'_>,
    out: &mut Vec<(RankKey, PaletteRow)>,
) {
    let row = catalog_entry_row(entry, timeframe, ctx.sources.quotes);
    let frecency = ctx.history.frecency(&row.id, ctx.now);
    let order = plugin_order(entry.installed_at, &entry.plugin_id);
    let mut key = rank_key(score, frecency, order, &row.id);
    key.context = context_points(entry, ctx.sources);
    out.push((key, row));
}

/// [`RankKey::context`] for `entry` (the palette mock's SPEC §4).
fn context_points(entry: &CatalogEntry, sources: &Sources<'_>) -> u8 {
    let from_source = sources
        .symbol_tabs
        .iter()
        .any(|tab| tab.current && tab.plugin_id == entry.plugin_id);
    let same_symbol = match &entry.entry.kind {
        EntryKind::Symbol(symbol) => sources.chart_symbol == Some(symbol.as_str()),
        EntryKind::File | EntryKind::Metric => false,
    };
    2 * u8::from(from_source) + u8::from(same_symbol)
}

fn match_add_plugins(
    body: &str,
    ctx: &QueryContext<'_>,
    aliases: &AliasContext,
    out: &mut Vec<(RankKey, PaletteRow)>,
) {
    let words = split_words(body);
    for plugin in ctx.sources.add_plugins {
        let candidate = MatchCandidate {
            title: &plugin.name,
            id: &plugin.plugin_id,
            aliases: &plugin.aliases,
            keywords: &plugin.keywords,
            is_app: false,
            sensitive: false,
        };
        let bare = match_candidate(body, &candidate, aliases);
        let parsed = match_add_with_args(&words, plugin, &candidate, aliases);
        let by_name = pick_better_match(bare, parsed)
            .map(|(score, parsed)| (score, add_plugin_row(plugin, parsed)));
        let by_alias = plugin
            .input_aliases
            .iter()
            .filter_map(|alias| match_input_alias((body, &words), plugin, alias, aliases))
            .min_by_key(|(score, _)| *score);
        // The plugin's own name wins a tie, since the row then says what the user typed.
        let found = match (by_name, by_alias) {
            (Some(name), Some(alias)) if alias.0 < name.0 => Some(alias),
            (Some(name), _) => Some(name),
            (None, alias) => alias,
        };
        if let Some((score, mut row)) = found {
            if row.why.is_none() {
                row.why = why_for(body, &candidate, aliases, &row);
            }
            let frecency = ctx.history.frecency(&row.id, ctx.now);
            let order = plugin_order(plugin.installed_at, &plugin.plugin_id);
            out.push((rank_key(score, frecency, order, &row.id), row));
        }
    }
}

fn match_add_with_args(
    words: &[String],
    plugin: &AddPlugin,
    candidate: &MatchCandidate<'_>,
    aliases: &AliasContext,
) -> Option<(MatchScore, ParsedAdd)> {
    let mut best: Option<(MatchScore, ParsedAdd)> = None;
    for split in (1..words.len()).rev() {
        let (head, tail) = words.split_at_checked(split)?;
        let name_query = head.join(" ");
        let Some(score) = match_candidate(&name_query, candidate, aliases) else {
            continue;
        };
        if best.as_ref().is_some_and(|(cur, _)| score >= *cur) {
            continue;
        }
        if let Some(parsed) = parse_add_inputs_for(
            &plugin.schema,
            tail,
            plugin.default_place,
            Some(&plugin.plugin_id),
        ) {
            best = Some((score, parsed));
        }
    }
    best
}

/// `plugin`'s row with the inputs `alias` sets, if the query names the alias alone or before
/// values.
fn match_input_alias(
    (body, words): (&str, &[String]),
    plugin: &AddPlugin,
    alias: &InputAlias,
    aliases: &AliasContext,
) -> Option<(MatchScore, PaletteRow)> {
    let (score, mut row) = if let Some(score) = score_input_alias(body, alias, aliases) {
        (score, input_alias_form_row(plugin, alias)?)
    } else {
        (1..words.len()).rev().find_map(|split| {
            let (name, values) = words.split_at_checked(split)?;
            let score = score_input_alias(&name.join(" "), alias, aliases)?;
            let parsed = parse_with_alias(plugin, alias, values)?;
            Some((score, add_plugin_row(plugin, Some(parsed))))
        })?
    };
    row.why = Some(alias.alias.clone());
    Some((score, row))
}

/// How well `name` matches `alias`, which it must equal or start.
fn score_input_alias(name: &str, alias: &InputAlias, aliases: &AliasContext) -> Option<MatchScore> {
    let candidate = MatchCandidate {
        title: "",
        id: "",
        aliases: core::slice::from_ref(&alias.alias),
        keywords: &[],
        is_app: false,
        sensitive: false,
    };
    // A later word of the alias isn't enough: `average 50` must not set the type that an alias
    // such as `simple average` stands for.
    match_name_before_value(name, &candidate, aliases)
        .filter(|score| score.tier != MatchTier::WordStart)
}

/// The row of an alias alone, which opens `plugin`'s form on the inputs `alias` sets.
fn input_alias_form_row(plugin: &AddPlugin, alias: &InputAlias) -> Option<PaletteRow> {
    let ParsedAdd { inputs, place, .. } = parse_with_alias(plugin, alias, &[])?;
    let mut row = add_plugin_row(plugin, None);
    row.hint = format_args_hint(Some(&alias.inputs));
    row.action = PaletteAction::OpenAddForm {
        plugin: plugin.plugin_id.clone(),
        inputs,
        place,
    };
    Some(row)
}

fn parse_with_alias(
    plugin: &AddPlugin,
    alias: &InputAlias,
    values: &[String],
) -> Option<ParsedAdd> {
    parse_add_inputs_over(
        &plugin.schema,
        values,
        plugin.default_place,
        Some(&plugin.plugin_id),
        &alias.inputs,
    )
}

fn match_settings(
    body: &str,
    ctx: &QueryContext<'_>,
    aliases: &AliasContext,
    out: &mut Vec<(RankKey, PaletteRow)>,
) {
    for setting in ctx.sources.settings {
        let plugin = match &setting.target {
            SettingTarget::App => None,
            SettingTarget::Node { plugin_id, .. }
            | SettingTarget::Series { plugin_id, .. }
            | SettingTarget::Defaults { plugin_id, .. } => Some(plugin_id.as_str()),
        };
        let candidate = MatchCandidate {
            title: &setting.field.label,
            id: &setting.field.name,
            aliases: &setting.field.aliases,
            keywords: &setting.field.keywords,
            is_app: plugin.is_none(),
            sensitive: false,
        };
        let bare = match_candidate(body, &candidate, aliases);
        let parsed = parse_setting_query_scored(
            &setting.field,
            body,
            |name_query| match_name_before_value(name_query, &candidate, aliases),
            Some(&setting.current),
            plugin,
        );
        if let Some((score, value)) = pick_better_match(bare, parsed) {
            let (origin, order) = setting_origin_and_order(setting, ctx.sources);
            let mut row = setting_row(setting, value, origin);
            row.why = why_for(body, &candidate, aliases, &row);
            let frecency = ctx.history.frecency(&row.id, ctx.now);
            out.push((rank_key(score, frecency, order, &row.id), row));
        }
    }
}

fn match_workspaces(body: &str, ctx: &QueryContext<'_>, out: &mut Vec<(RankKey, PaletteRow)>) {
    for ws in ctx.sources.workspaces {
        // The name only: a folder path's words would make a workspace the match for anything
        // its path holds, such as `btc` in `~/Desks/btc-swing`.
        if let Some(score) = match_text(body, &ws.name) {
            let row = workspace_row(ws, ctx);
            let frecency = ctx.history.frecency(&row.id, ctx.now);
            out.push((rank_key(score, frecency, InstallOrder::App, &row.id), row));
        }
    }
}

fn app_command_row(entry: &AppCommand, arguments: Option<Settings>) -> PaletteRow {
    let sensitive = entry.command.flags.sensitive;
    let hint = format_args_hint(arguments.as_ref());
    let action = match (&entry.command.parameters, arguments) {
        (Some(schema), None) => PaletteAction::OpenCommandForm {
            owner: CommandOwner::App,
            command: entry.command.id.clone(),
            arguments: schema.defaults(),
        },
        (_, args) => PaletteAction::RunAppCommand {
            command: entry.command.id.clone(),
            arguments: args,
        },
    };
    PaletteRow {
        value: None,
        why: None,
        id: RowId::app_command(&entry.command.id),
        kind: RowKind::Command,
        icon: RowIcon::Command,
        origin: RowOrigin::App,
        group: RowGroup::Commands,
        title: entry.command.title.clone(),
        hint,
        shortcut: entry.shortcut.clone(),
        toggled_on: entry.toggled_on,
        quote: None,
        sensitive,
        can_be_default: !sensitive,
        action,
    }
}

fn plugin_command_row(entry: &PluginCommand, arguments: Option<Settings>) -> PaletteRow {
    let sensitive = is_sensitive_command(&entry.command, Some(&entry.manifest));
    // The plugin's name is the row's origin, which the palette shows at the row's end.
    let hint = format_args_hint(arguments.as_ref());
    let action = match (&entry.command.parameters, arguments) {
        (Some(schema), None) => PaletteAction::OpenCommandForm {
            owner: CommandOwner::Plugin(entry.plugin_id.clone()),
            command: entry.command.id.clone(),
            arguments: schema.defaults(),
        },
        (_, args) => PaletteAction::RunPluginCommand {
            plugin: entry.plugin_id.clone(),
            command: entry.command.id.clone(),
            arguments: args,
        },
    };
    PaletteRow {
        value: None,
        why: None,
        id: RowId::plugin_command(&entry.plugin_id, &entry.command.id),
        kind: RowKind::Command,
        icon: RowIcon::Command,
        origin: RowOrigin::Plugin {
            id: entry.plugin_id.clone(),
            name: entry.plugin_name.clone(),
            bundled: entry.bundled,
            installed_at: entry.installed_at,
        },
        group: RowGroup::Commands,
        title: entry.command.title.clone(),
        hint,
        shortcut: entry.shortcut.clone(),
        toggled_on: entry.toggled_on,
        quote: None,
        sensitive,
        can_be_default: !sensitive,
        action,
    }
}

pub(super) fn catalog_entry_row(
    entry: &CatalogEntry,
    timeframe: Option<usize>,
    quotes: &[SymbolQuote],
) -> PaletteRow {
    let icon = match &entry.entry.kind {
        EntryKind::Symbol(_) => RowIcon::Symbol,
        EntryKind::File => RowIcon::File,
        EntryKind::Metric => RowIcon::Metric,
    };
    let tf_label = timeframe
        .and_then(|idx| entry.entry.timeframes.get(idx))
        .map(achart_abi::catalog::Timeframe::chart_timeframe);
    let title = match &tf_label {
        Some(tf) => format!("{} {tf}", entry.entry.title),
        None => entry.entry.title.clone(),
    };
    // The source's name is the row's origin, which the palette shows at the row's end.
    let hint = entry.entry.detail.clone();
    PaletteRow {
        value: None,
        why: None,
        id: RowId::catalog_entry(&entry.plugin_id, &entry.entry.id),
        kind: RowKind::Symbol,
        icon,
        origin: RowOrigin::Plugin {
            id: entry.plugin_id.clone(),
            name: entry.plugin_name.clone(),
            bundled: entry.bundled,
            installed_at: entry.installed_at,
        },
        group: RowGroup::Symbols,
        title,
        hint,
        shortcut: None,
        toggled_on: None,
        quote: quotes
            .iter()
            .find(|quote| quote.plugin_id == entry.plugin_id && quote.entry_id == entry.entry.id)
            .cloned(),
        sensitive: false,
        can_be_default: true,
        action: PaletteAction::OpenCatalogEntry {
            plugin: entry.plugin_id.clone(),
            entry_id: entry.entry.id.clone(),
            timeframe,
        },
    }
}

fn add_plugin_row(plugin: &AddPlugin, parsed: Option<ParsedAdd>) -> PaletteRow {
    let (hint, action) = add_hint_and_action(plugin, parsed);
    PaletteRow {
        value: None,
        why: None,
        id: RowId::add_plugin(&plugin.plugin_id),
        kind: RowKind::Add,
        icon: RowIcon::Add,
        origin: RowOrigin::Plugin {
            id: plugin.plugin_id.clone(),
            name: plugin.name.clone(),
            bundled: plugin.bundled,
            installed_at: plugin.installed_at,
        },
        group: RowGroup::Add,
        title: plugin.name.clone(),
        hint,
        shortcut: None,
        toggled_on: None,
        quote: None,
        sensitive: false,
        can_be_default: true,
        action,
    }
}

fn add_hint_and_action(plugin: &AddPlugin, parsed: Option<ParsedAdd>) -> (String, PaletteAction) {
    if let Some(parsed) = parsed {
        let place_label = match parsed.place {
            PanePlace::Price => "price pane",
            PanePlace::New => "new pane",
        };
        let args_hint = format_args_hint(Some(&parsed.inputs));
        let hint = if args_hint.is_empty() {
            String::from(place_label)
        } else {
            format!("{args_hint} · {place_label}")
        };
        return (
            hint,
            PaletteAction::AddPlugin {
                plugin: plugin.plugin_id.clone(),
                inputs: parsed.inputs,
                place: parsed.place,
            },
        );
    }
    let has_inputs = plugin.schema.groups.iter().any(|group| {
        group.role == achart_abi::settings_schema::GroupRole::Inputs && !group.fields.is_empty()
    });
    if has_inputs {
        (
            String::from("Configure inputs"),
            PaletteAction::OpenAddForm {
                plugin: plugin.plugin_id.clone(),
                inputs: plugin.schema.defaults(),
                place: plugin.default_place,
            },
        )
    } else {
        (
            String::new(),
            PaletteAction::AddPlugin {
                plugin: plugin.plugin_id.clone(),
                inputs: Settings::new(),
                place: plugin.default_place,
            },
        )
    }
}

fn setting_row(setting: &PaletteSetting, parsed: Option<Setting>, origin: RowOrigin) -> PaletteRow {
    let id = setting_row_id(setting);
    let prefix = match &setting.target {
        SettingTarget::App => setting.group_label.clone(),
        SettingTarget::Node { node_name, .. } => node_name.clone(),
        SettingTarget::Series { series_name, .. } => series_name.clone(),
        SettingTarget::Defaults { plugin_name, .. } => format!("Defaults for {plugin_name}"),
    };
    let field = setting.field.name.clone();
    let (hint, action) = match parsed {
        Some(value) => {
            let label = value_label(&setting.field, &value);
            let action = match &setting.target {
                SettingTarget::App => PaletteAction::SetAppSetting { field, value },
                SettingTarget::Node { node, .. } => PaletteAction::SetNodeSetting {
                    node: *node,
                    field,
                    value,
                },
                SettingTarget::Series { series, .. } => PaletteAction::SetSeriesSetting {
                    series: *series,
                    field,
                    value,
                },
                SettingTarget::Defaults { plugin_id, .. } => PaletteAction::SetDefaultSetting {
                    plugin: plugin_id.clone(),
                    field,
                    value,
                },
            };
            (format!("{prefix} · set to {label}"), action)
        }
        None => (
            prefix,
            PaletteAction::OpenSettingInForm {
                target: setting.target.clone(),
                field,
            },
        ),
    };
    PaletteRow {
        value: current_value(&setting.field, &setting.current),
        why: None,
        id,
        kind: RowKind::Setting,
        icon: RowIcon::Setting,
        origin,
        group: RowGroup::Settings,
        title: setting.field.label.clone(),
        hint,
        shortcut: None,
        toggled_on: None,
        quote: None,
        sensitive: false,
        can_be_default: true,
        action,
    }
}

/// What a setting's row shows at its end for `current` (the palette mock's SPEC §1): a switch
/// for a boolean, otherwise the value as a form shows it, or nothing for an empty one.
fn current_value(field: &Field, current: &Setting) -> Option<RowValue> {
    if let Setting::Bool(on) = current {
        return Some(RowValue::Switch(*on));
    }
    let label = value_label(field, current);
    (!label.is_empty()).then_some(RowValue::Text(label))
}

/// `value` of `field` as a form shows it: a choice's label rather than its value, and a
/// number with its unit.
fn value_label(field: &Field, value: &Setting) -> String {
    let plain = format_setting_value(value);
    match &field.kind {
        FieldKind::Choice { options, .. } => options
            .iter()
            .find(|option| option.value == plain)
            .map_or(plain, |option| option.label.clone()),
        FieldKind::Int { unit, .. } | FieldKind::F64 { unit, .. } => {
            if unit.is_empty() {
                plain
            } else {
                format!("{plain} {unit}")
            }
        }
        FieldKind::Bool { .. }
        | FieldKind::Text { .. }
        | FieldKind::Colour { .. }
        | FieldKind::LineStyle { .. }
        | FieldKind::Column { .. } => plain,
    }
}

fn setting_origin_and_order(
    setting: &PaletteSetting,
    sources: &Sources<'_>,
) -> (RowOrigin, InstallOrder) {
    match &setting.target {
        SettingTarget::App => (RowOrigin::App, InstallOrder::App),
        SettingTarget::Node {
            node_name: name,
            plugin_id,
            ..
        }
        | SettingTarget::Series {
            series_name: name,
            plugin_id,
            ..
        }
        | SettingTarget::Defaults {
            plugin_name: name,
            plugin_id,
        } => {
            let fallback = name;
            let (name, bundled, installed_at) = lookup_plugin_meta(plugin_id, sources).unwrap_or((
                fallback.as_str(),
                false,
                Timestamp(i64::MAX),
            ));
            let origin = RowOrigin::Plugin {
                id: plugin_id.clone(),
                name: String::from(name),
                bundled,
                installed_at,
            };
            let order = plugin_order(installed_at, plugin_id);
            (origin, order)
        }
    }
}

fn lookup_plugin_meta<'a>(
    plugin_id: &str,
    sources: &'a Sources<'a>,
) -> Option<(&'a str, bool, Timestamp)> {
    if let Some(plugin) = sources
        .add_plugins
        .iter()
        .find(|p| p.plugin_id == plugin_id)
    {
        return Some((plugin.name.as_str(), plugin.bundled, plugin.installed_at));
    }
    if let Some(entry) = sources
        .catalog_entries
        .iter()
        .find(|e| e.plugin_id == plugin_id)
    {
        return Some((
            entry.plugin_name.as_str(),
            entry.bundled,
            entry.installed_at,
        ));
    }
    if let Some(command) = sources
        .plugin_commands
        .iter()
        .find(|c| c.plugin_id == plugin_id)
    {
        return Some((
            command.plugin_name.as_str(),
            command.bundled,
            command.installed_at,
        ));
    }
    sources
        .series_plugins
        .iter()
        .find(|p| p.plugin_id == plugin_id)
        .map(|p| (p.name.as_str(), p.bundled, p.installed_at))
}

/// `ws`'s row. Its hint says how long ago it was saved, if the app knows. When another workspace
/// has its name the folder comes first, so the user can tell which one Enter opens.
fn workspace_row(ws: &Workspace, ctx: &QueryContext<'_>) -> PaletteRow {
    let namesakes = ctx
        .sources
        .workspaces
        .iter()
        .filter(|other| other.name.eq_ignore_ascii_case(&ws.name))
        .count();
    let folder = (namesakes > 1).then(|| ws.folder.clone());
    let saved = ws.saved.map(|saved| time_ago(saved, ctx.now));
    let hint = match (folder, saved) {
        (Some(folder), Some(saved)) => format!("{folder} · {saved}"),
        (Some(only), None) | (None, Some(only)) => only,
        (None, None) => String::new(),
    };
    PaletteRow {
        why: None,
        id: RowId::workspace(&ws.folder),
        kind: RowKind::Workspace,
        icon: RowIcon::Workspace,
        origin: RowOrigin::App,
        group: RowGroup::Workspaces,
        title: ws.name.clone(),
        hint,
        shortcut: None,
        toggled_on: None,
        quote: None,
        sensitive: false,
        can_be_default: true,
        value: workspace_status(ws).map(RowValue::Text),
        action: PaletteAction::OpenWorkspace {
            folder: ws.folder.clone(),
        },
    }
}

/// What a workspace's row says at its end: "Current" for the one open now, otherwise how many
/// charts it holds (the palette mock's SPEC §1), or nothing when the app doesn't know.
fn workspace_status(ws: &Workspace) -> Option<String> {
    match (ws.current, ws.charts) {
        (true, _) => Some(String::from("Current")),
        (false, Some(1)) => Some(String::from("1 chart")),
        (false, Some(count)) => Some(format!("{count} charts")),
        (false, None) => None,
    }
}

/// The time from `then` to `now` in the largest unit that fits, such as `2 h ago`.
///
/// Less than a minute is `Just now`. So is a `then` later than `now`, which happens when the file
/// came from a machine whose clock runs ahead. `Yesterday` or a date would need the user's time
/// zone, which the palette doesn't have.
fn time_ago(then: Timestamp, now: Timestamp) -> String {
    const MINUTE: i64 = 60_000_000_000;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: i64 = 24 * HOUR;
    const UNITS: [(i64, &str); 5] = [
        (365 * DAY, "y"),
        (7 * DAY, "wk"),
        (DAY, "d"),
        (HOUR, "h"),
        (MINUTE, "min"),
    ];
    let elapsed = now.0.saturating_sub(then.0);
    UNITS
        .into_iter()
        .find(|(length, _)| elapsed >= *length)
        .map_or_else(
            || String::from("Just now"),
            |(length, unit)| format!("{} {unit} ago", elapsed / length),
        )
}

fn setting_row_id(setting: &PaletteSetting) -> RowId {
    match &setting.target {
        SettingTarget::App => RowId::app_setting(&setting.field.name),
        SettingTarget::Node { node, .. } => RowId::node_setting(*node, &setting.field.name),
        SettingTarget::Series { series, .. } => RowId::series_setting(*series, &setting.field.name),
        SettingTarget::Defaults { plugin_id, .. } => {
            RowId::default_setting(plugin_id, &setting.field.name)
        }
    }
}

fn plugin_order(installed_at: Timestamp, plugin_id: &str) -> InstallOrder {
    InstallOrder::Plugin {
        installed_at,
        plugin_id: String::from(plugin_id),
    }
}

fn frecency_for(row: &PaletteRow, history: &History, now: Timestamp) -> u64 {
    if row.sensitive {
        0
    } else {
        history.frecency(&row.id, now)
    }
}

fn rank_key(
    match_score: MatchScore,
    frecency: u64,
    install_order: InstallOrder,
    id: &RowId,
) -> RankKey {
    RankKey {
        match_score,
        context: 0,
        frecency,
        install_order,
        id: id.clone(),
    }
}

fn format_args_hint(settings: Option<&Settings>) -> String {
    let Some(settings) = settings else {
        return String::new();
    };
    let mut parts = Vec::new();
    for (name, value) in settings.iter() {
        parts.push(format!("{name}={}", format_setting_value(value)));
    }
    parts.join(", ")
}
