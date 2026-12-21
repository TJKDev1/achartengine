//! The rows of a symbol's level: its timeframes, then the app's commands that act on a symbol
//! (ADR 0075's amendment for #708, the palette mock's SPEC §6).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use achart_abi::catalog::EntryKind;
use achart_core::{Setting, Settings};

use crate::history::RowId;

use super::build::{ArgumentStringCap, validate_command_args};
use super::{
    CatalogEntry, PaletteAction, PaletteRow, RowGroup, RowIcon, RowKind, RowOrigin, Sources,
};

/// The parameter of a [`Sources::symbol_commands`] command that takes the symbol.
pub const SYMBOL_ARGUMENT: &str = "symbol";

/// The parameter of a [`Sources::symbol_commands`] command that takes the symbol's source
/// plugin id, if the command declares it.
pub const SOURCE_ARGUMENT: &str = "source";

/// The rows of `entry`'s level and the index of the row Enter runs. First comes one row per
/// timeframe the entry lists, each opening the entry on that timeframe. Then comes a row for
/// each of [`Sources::symbol_commands`] that the app declares, that isn't sensitive, and whose
/// parameters accept the symbol.
///
/// The row Enter runs is the timeframe the current chart shows, or the first timeframe, or
/// `None` when the entry lists none. A file or a metric has no symbol, so it gets its
/// timeframes alone.
#[must_use]
pub fn symbol_level_rows(
    entry: &CatalogEntry,
    sources: &Sources<'_>,
) -> (Vec<PaletteRow>, Option<usize>) {
    let mut rows: Vec<PaletteRow> = entry
        .entry
        .timeframes
        .iter()
        .enumerate()
        .map(|(index, timeframe)| {
            let name = timeframe.chart_timeframe();
            level_row(
                RowId::for_symbol(&entry.plugin_id, &entry.entry.id, &format!("tf:{name}")),
                name,
                (RowKind::Symbol, RowIcon::Symbol, RowGroup::Symbols),
                PaletteAction::OpenCatalogEntry {
                    plugin: entry.plugin_id.clone(),
                    entry_id: entry.entry.id.clone(),
                    timeframe: Some(index),
                },
            )
        })
        .collect();
    let current = sources
        .chart_timeframe
        .and_then(|shown| rows.iter().position(|row| row.title == shown));
    // Computed before the commands are added, so Enter starts on a timeframe, never a command.
    let default = current.or_else(|| (!rows.is_empty()).then_some(0));
    if let EntryKind::Symbol(symbol) = &entry.entry.kind {
        rows.extend(
            sources
                .symbol_commands
                .iter()
                .filter_map(|id| symbol_command_row(id, symbol, entry, sources)),
        );
    }
    (rows, default)
}

/// The row running the app command `id` on `symbol` from `entry`, or `None` if the app
/// doesn't declare the command, it is sensitive, it takes no parameters, or its parameters
/// refuse the arguments.
fn symbol_command_row(
    id: &str,
    symbol: &str,
    entry: &CatalogEntry,
    sources: &Sources<'_>,
) -> Option<PaletteRow> {
    let target = sources
        .app_commands
        .iter()
        .find(|command| command.command.id == id)?;
    let command = &target.command;
    // A sensitive command is never offered unasked (ADR 0075).
    if command.flags.sensitive {
        return None;
    }
    let schema = command.parameters.as_ref()?;
    let mut arguments = Settings::new().with(SYMBOL_ARGUMENT, Setting::Str(String::from(symbol)));
    let takes_source = schema
        .groups
        .iter()
        .flat_map(|group| group.fields.iter())
        .any(|field| field.name == SOURCE_ARGUMENT);
    if takes_source {
        arguments = arguments.with(SOURCE_ARGUMENT, Setting::Str(entry.plugin_id.clone()));
    }
    let arguments =
        validate_command_args(command, Some(arguments), ArgumentStringCap::Unbounded).ok()?;
    let mut row = level_row(
        RowId::for_symbol(&entry.plugin_id, &entry.entry.id, &format!("cmd:{id}")),
        command.title.clone(),
        (RowKind::Command, RowIcon::Command, RowGroup::Commands),
        PaletteAction::RunAppCommand {
            command: command.id.clone(),
            arguments,
        },
    );
    row.shortcut.clone_from(&target.shortcut);
    row.toggled_on = target.toggled_on;
    Some(row)
}

/// One of the level's rows: a timeframe in the Symbols group, which the level heads
/// "Timeframes", or a command in the Commands group, headed "Actions".
fn level_row(
    id: RowId,
    title: String,
    (kind, icon, group): (RowKind, RowIcon, RowGroup),
    action: PaletteAction,
) -> PaletteRow {
    PaletteRow {
        id,
        kind,
        icon,
        origin: RowOrigin::App,
        group,
        title,
        hint: String::new(),
        shortcut: None,
        toggled_on: None,
        quote: None,
        sensitive: false,
        can_be_default: true,
        value: None,
        // No alias found these rows: the level lists them whatever was typed.
        why: None,
        action,
    }
}
