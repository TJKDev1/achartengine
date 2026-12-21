//! A symbol's level: its timeframes, then the app's commands that act on it (#708).

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::catalog::{EntryKind, TimeUnit, Timeframe};
use achart_abi::commands::CommandFlags;
use achart_abi::settings_schema::{FieldKind, Group, GroupRole, SettingsSchema};
use achart_core::{Setting, Settings, Timestamp};

use super::sample_entry;
use crate::history::{History, HistoryEntry, RowId, Sensitivity};
use crate::rows::{AppCommand, CatalogEntry, PaletteAction, RowKind, Sources, symbol_level_rows};
use crate::test_support::{app_cmd, field};

/// `BTCUSDT` on 4h, 1d and 1w.
fn entry() -> CatalogEntry {
    let mut entry = sample_entry("BTCUSDT", "BTC/USDT");
    let timeframe = |count, unit| Timeframe {
        count,
        unit,
        settings: Settings::new(),
    };
    entry.entry.timeframes = vec![
        timeframe(4, TimeUnit::Hours),
        timeframe(1, TimeUnit::Days),
        timeframe(1, TimeUnit::Weeks),
    ];
    entry
}

/// A schema of text fields named `names`.
fn text_fields(names: &[&str]) -> SettingsSchema {
    SettingsSchema {
        version: 1,
        groups: vec![Group {
            label: String::from("Symbol"),
            role: GroupRole::Inputs,
            fields: names
                .iter()
                .map(|name| {
                    field(
                        name,
                        name,
                        FieldKind::Text {
                            default: String::new(),
                        },
                    )
                })
                .collect(),
        }],
        presets: Vec::new(),
        steps: Vec::new(),
    }
}

fn command(id: &str, title: &str, fields: &[&str]) -> AppCommand {
    let mut command = app_cmd(id, title);
    command.command = command.command.with_parameters(text_fields(fields));
    command
}

fn titles(rows: &[crate::rows::PaletteRow]) -> Vec<&str> {
    rows.iter().map(|row| row.title.as_str()).collect()
}

#[test]
fn a_symbols_level_lists_its_timeframes_and_starts_on_the_charts() {
    let entry = entry();
    let sources = Sources {
        chart_timeframe: Some("1d"),
        ..Sources::default()
    };
    let (rows, default) = symbol_level_rows(&entry, &sources);
    assert_eq!(titles(&rows), ["4h", "1d", "1w"]);
    assert_eq!(default, Some(1), "the chart's timeframe");
    assert_eq!(
        rows.get(2).map(|row| (&row.id, &row.action)),
        Some((
            &RowId::for_symbol("ex.bin", "BTCUSDT", "tf:1w"),
            &PaletteAction::OpenCatalogEntry {
                plugin: String::from("ex.bin"),
                entry_id: String::from("BTCUSDT"),
                timeframe: Some(2),
            }
        )),
        "a timeframe opens the entry on it"
    );
    assert!(
        rows.iter().all(|row| !row.id.is_storable()),
        "a level's rows stay out of Recent"
    );

    let elsewhere = Sources {
        chart_timeframe: Some("15m"),
        ..Sources::default()
    };
    assert_eq!(
        symbol_level_rows(&entry, &elsewhere).1,
        Some(0),
        "the first timeframe when the chart's isn't listed"
    );
    let mut bare = entry.clone();
    bare.entry.timeframes.clear();
    assert_eq!(
        symbol_level_rows(&bare, &Sources::default()),
        (Vec::new(), None),
        "no timeframes, no commands named: no rows"
    );
}

/// The app's commands for a symbol's level, and the ids the app names: Add alert (keys Alt A,
/// a toggle that is on) and Compare take the symbol, Compare its source too; Note takes other text, the bare one
/// nothing, Trade is sensitive and `app.missing` isn't declared.
fn named_commands() -> (Vec<AppCommand>, Vec<String>) {
    let mut sensitive = command("app.trade", "Trade", &["symbol"]);
    sensitive.command = sensitive.command.with_flags(CommandFlags {
        sensitive: true,
        ..CommandFlags::default()
    });
    let mut alert = command("app.alert", "Add alert", &["symbol"]);
    alert.shortcut = Some(String::from("Alt A"));
    alert.toggled_on = Some(true);
    let commands = vec![
        alert,
        command("app.compare", "Compare with current", &["symbol", "source"]),
        command("app.note", "Note", &["text"]),
        app_cmd("app.bare", "No parameters"),
        sensitive,
    ];
    let ids = [
        "app.alert",
        "app.compare",
        "app.note",
        "app.bare",
        "app.trade",
        "app.missing",
    ]
    .iter()
    .map(|id| String::from(*id))
    .collect();
    (commands, ids)
}

#[test]
fn recent_counts_timeframes_and_commands_as_picks_of_the_catalog_entry() {
    let mut entry = entry();
    entry.entry.id = String::from("spot:BTC:USDT");
    let (commands, symbol_commands) = named_commands();
    let sources = Sources {
        app_commands: &commands,
        symbol_commands: &symbol_commands,
        ..Sources::default()
    };
    let (rows, _) = symbol_level_rows(&entry, &sources);
    let id = RowId::catalog_entry("ex.bin", "spot:BTC:USDT");
    assert_eq!(id.catalog_key(), Some(("ex.bin", "spot:BTC:USDT")));
    let mut history = History::new();
    assert!(history.record(&id, Sensitivity::Normal, Timestamp(1)));
    for row in &rows {
        assert_eq!(row.id.catalog_key(), id.catalog_key());
        assert!(history.record(&row.id, Sensitivity::Normal, Timestamp(2)));
    }
    // Three timeframes and two commands, including Add alert which takes no source.
    assert_eq!(
        history.entries(),
        [HistoryEntry {
            id,
            count: 6,
            last_used: Timestamp(2),
        }]
    );
}

#[test]
fn only_declared_safe_commands_that_take_the_symbol_follow_the_timeframes() {
    let entry = entry();
    let (commands, symbol_commands) = named_commands();
    let sources = Sources {
        app_commands: &commands,
        symbol_commands: &symbol_commands,
        ..Sources::default()
    };
    let (rows, _) = symbol_level_rows(&entry, &sources);
    let commands: Vec<_> = rows
        .iter()
        .filter(|row| row.kind == RowKind::Command)
        .map(|row| {
            (
                row.title.as_str(),
                row.shortcut.as_deref(),
                row.toggled_on,
                &row.action,
            )
        })
        .collect();
    let symbol = || Settings::new().with("symbol", Setting::Str(String::from("BTC/USDT")));
    assert_eq!(
        commands,
        [
            (
                "Add alert",
                Some("Alt A"),
                Some(true),
                &PaletteAction::RunAppCommand {
                    command: String::from("app.alert"),
                    arguments: Some(symbol()),
                }
            ),
            (
                "Compare with current",
                None,
                None,
                &PaletteAction::RunAppCommand {
                    command: String::from("app.compare"),
                    arguments: Some(symbol().with("source", Setting::Str(String::from("ex.bin")))),
                }
            ),
        ],
        "only declared, unsensitive commands that take the symbol, after the timeframes"
    );
    assert_eq!(
        titles(rows.get(..3).unwrap_or_default()),
        ["4h", "1d", "1w"]
    );

    let mut file = entry;
    file.entry.kind = EntryKind::File;
    assert_eq!(
        titles(&symbol_level_rows(&file, &sources).0),
        ["4h", "1d", "1w"],
        "a file has no symbol for the commands"
    );
}
