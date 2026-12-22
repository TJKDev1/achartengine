use std::error::Error as _;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};

use achart_abi::Settings;
use achart_abi::commands::{Command, CommandFlags};
use achart_abi::settings_schema::{ToSchema as _, check_static};
use achart_core::{NodeId, Timestamp};
use achart_host::settings_schema::{FieldKind, StaticGroup, StaticSettingsSchema};
use achart_palette::{
    AppCommand, HistoryEntry, HistoryError, MAX_HISTORY_ENTRIES, NoIntents, PaletteAction,
    PaletteRow, QueryContext, RowGroup, RowIcon, RowId, RowKind, RowOrigin, Sensitivity, Sources,
    build_rows,
};

use super::*;
use crate::Preferences;
use crate::tests::empty_folder;

fn file_names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn sample_row(id: RowId, kind: RowKind, sensitive: bool) -> PaletteRow {
    PaletteRow {
        value: None,
        why: None,
        id,
        kind,
        icon: RowIcon::Command,
        origin: RowOrigin::App,
        group: RowGroup::Commands,
        title: "Sample".to_owned(),
        hint: String::new(),
        shortcut: None,
        toggled_on: None,
        quote: None,
        sensitive,
        can_be_default: !sensitive,
        action: PaletteAction::NoOp,
    }
}

fn sample_app_commands() -> Vec<AppCommand> {
    vec![
        AppCommand {
            command: Command::new("view.reset", "Reset View"),
            shortcut: None,
            toggled_on: None,
        },
        AppCommand {
            command: Command::new("broker.flatten", "Flatten All").with_flags(CommandFlags {
                undoable: false,
                plannable: false,
                sensitive: true,
                toggle: false,
            }),
            shortcut: None,
            toggled_on: None,
        },
    ]
}

#[cfg(windows)]
fn is_windows_sharing_error(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(32)
}

#[test]
fn beside_places_history_next_to_preferences() {
    let cases = [
        (
            "nested data folder",
            Path::new("/data/achart/preferences.toml"),
            PathBuf::from("/data/achart/palette-history"),
        ),
        (
            "relative file name",
            Path::new("preferences.toml"),
            PathBuf::from(PALETTE_HISTORY_FILE),
        ),
        (
            "root directory",
            Path::new("/"),
            PathBuf::from(PALETTE_HISTORY_FILE),
        ),
    ];
    for (case, preferences, expected) in cases {
        assert_eq!(PaletteHistoryFile::beside(preferences), expected, "{case}");
    }
}

#[test]
fn app_setting_schema_defaults_and_preferences_round_trip() {
    const CUSTOM_FIELDS: [StaticField; 1] = [palette_history_field()];
    const CUSTOM_GROUP: StaticGroup = StaticGroup::inputs("Palette", &CUSTOM_FIELDS);
    let schema = StaticSettingsSchema::new(&[PALETTE_HISTORY]);
    assert_eq!(check_static(&schema), Ok(()), "default group schema valid");
    assert_eq!(
        check_static(&StaticSettingsSchema::new(&[CUSTOM_GROUP])),
        Ok(()),
        "custom group schema valid"
    );

    let schema = schema.to_schema();
    let field = schema.field(PALETTE_HISTORY_SETTING).unwrap();
    assert_eq!(field.label, "Keep palette history");
    assert_eq!(field.kind, FieldKind::Bool { default: true });
    assert!(
        palette_history_enabled(&Settings::new()),
        "absent defaults true"
    );
    assert!(
        palette_history_enabled(&schema.defaults()),
        "schema default true"
    );
    assert!(
        !palette_history_enabled(&Settings::new().with(PALETTE_HISTORY_SETTING, false)),
        "false disables"
    );
    assert!(
        palette_history_enabled(&Settings::new().with(PALETTE_HISTORY_SETTING, "not-a-bool")),
        "wrong type falls back to true"
    );

    let folder = empty_folder("palette-history-prefs");
    let prefs_path = folder.join("preferences.toml");
    let mut prefs = Preferences::open(&prefs_path).unwrap();
    let pages = prefs.pages(&schema, []);
    assert_eq!(pages.len(), 1, "app settings page built");
    prefs
        .set_app_value(&schema, PALETTE_HISTORY_SETTING, false)
        .unwrap();
    let reopened = Preferences::open(&prefs_path).unwrap();
    assert!(!palette_history_enabled(&reopened.app(&schema)));

    let mut history =
        PaletteHistoryFile::open(PaletteHistoryFile::beside(reopened.path())).unwrap();
    history.apply_settings(&reopened.app(&schema));
    assert!(
        !history.is_enabled(),
        "applied false setting from preferences"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn round_trip_persists_storable_rows_counts_timestamps_and_escapes() {
    let folder = empty_folder("palette-history-round-trip");
    let prefs_path = folder.join("preferences.toml");
    let path = PaletteHistoryFile::beside(&prefs_path);
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(file.path(), path);
    assert!(!file.is_safe_mode());
    assert!(file.is_enabled());
    assert!(file.history().is_empty());

    let ids = [
        RowId::app_command("view.reset"),
        RowId::plugin_command("acme.tools", "recalc"),
        RowId::catalog_entry("ex.bin", "BTCUSDT"),
        RowId::add_plugin("acme.rsi"),
        RowId::app_setting("crosshair"),
        RowId::node_setting(NodeId::from_index(4), "period"),
        RowId::workspace("/tmp/ws\twith\\slash\nline\rcr"),
    ];
    for (idx, id) in ids.iter().enumerate() {
        let ts = Timestamp(1_000 + i64::try_from(idx).unwrap());
        assert!(
            file.record(id, Sensitivity::Normal, ts).unwrap(),
            "records {id}"
        );
    }
    assert!(
        file.record(&ids[0], Sensitivity::Normal, Timestamp(9_000))
            .unwrap(),
        "second pick updates count and timestamp"
    );

    let raw = fs::read_to_string(&path).unwrap();
    assert!(
        raw.starts_with("achart-palette-history 1\n"),
        "header: {raw}"
    );
    assert!(
        raw.contains("2\t9000\tcmd:app:view.reset\n"),
        "updated entry: {raw}"
    );
    assert_eq!(
        file_names(&folder),
        [PALETTE_HISTORY_FILE],
        "no leftover partials"
    );

    let reopened = PaletteHistoryFile::open(&path).unwrap();
    assert!(
        reopened.warnings().is_empty(),
        "clean reopen has no warnings"
    );
    assert_eq!(reopened, file, "reopened history matches saved state");
    assert_eq!(
        reopened.history().get(&ids[0]),
        Some(HistoryEntry {
            id: ids[0].clone(),
            count: 2,
            last_used: Timestamp(9_000),
        })
    );
    assert!(reopened.history().frecency(&ids[0], Timestamp(9_000)) > 0);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn evicts_oldest_entries_beyond_200_and_persists_cap() {
    let folder = empty_folder("palette-history-cap");
    let path = PaletteHistoryFile::beside(&folder.join("preferences.toml"));
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    for i in 0..MAX_HISTORY_ENTRIES {
        let id = RowId::app_command(&format!("c{i:03}"));
        let ts = if i < 2 {
            Timestamp(100)
        } else {
            Timestamp(1_000 + i64::try_from(i).unwrap())
        };
        assert!(file.record(&id, Sensitivity::Normal, ts).unwrap());
    }
    assert_eq!(file.history().len(), MAX_HISTORY_ENTRIES);

    let newest = RowId::app_command("newest");
    assert!(
        file.record(&newest, Sensitivity::Normal, Timestamp(999_999))
            .unwrap()
    );
    assert_eq!(file.history().len(), MAX_HISTORY_ENTRIES);
    assert!(file.history().get(&RowId::app_command("c000")).is_none());
    assert!(file.history().get(&RowId::app_command("c001")).is_some());
    assert!(file.history().get(&newest).is_some());

    let reopened = PaletteHistoryFile::open(&path).unwrap();
    assert!(reopened.warnings().is_empty());
    assert_eq!(reopened, file);
    fs::remove_dir_all(folder).unwrap();
}

fn excluded_rows() -> [(&'static str, RowId, Sensitivity); 9] {
    [
        (
            "sensitive app command",
            RowId::app_command("broker.flatten"),
            Sensitivity::Sensitive,
        ),
        (
            "provider row",
            RowId::provider("p.search", "r1"),
            Sensitivity::Normal,
        ),
        (
            "provider search",
            RowId::provider_search("p.search"),
            Sensitivity::Normal,
        ),
        (
            "provider status",
            RowId::provider_status("p.search"),
            Sensitivity::Normal,
        ),
        (
            "trust row",
            RowId::trust("p.untrusted"),
            Sensitivity::Normal,
        ),
        ("ask row", RowId::ask("p.ai"), Sensitivity::Normal),
        (
            "intent row",
            RowId::intent("alert-btc"),
            Sensitivity::Normal,
        ),
        ("plan step", RowId::plan_step(0), Sensitivity::Normal),
        ("plan run", RowId::plan_run(), Sensitivity::Normal),
    ]
}

#[test]
fn excludes_provider_sensitive_and_non_storable_rows_from_memory_and_disk() {
    let folder = empty_folder("palette-history-exclude");
    let path = PaletteHistoryFile::beside(&folder.join("preferences.toml"));
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let ts = Timestamp(5_000);
    let excluded = excluded_rows();

    for (case, id, sensitivity) in &excluded {
        assert!(
            !file.record(id, *sensitivity, ts).unwrap(),
            "{case} skipped"
        );
    }
    assert!(file.history().is_empty(), "none recorded");
    assert!(
        !path.exists(),
        "no file created when only excluded rows recorded"
    );

    let allowed = RowId::app_command("view.reset");
    assert!(file.record(&allowed, Sensitivity::Normal, ts).unwrap());
    for (case, id, sensitivity) in &excluded {
        assert!(
            !file.record(id, *sensitivity, ts).unwrap(),
            "{case} skipped after save"
        );
    }
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "achart-palette-history 1\n1\t5000\tcmd:app:view.reset\n"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn record_row_enforces_row_kind_and_sensitivity() {
    let folder = empty_folder("palette-history-row-kinds");
    let path = PaletteHistoryFile::beside(&folder.join("preferences.toml"));
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let ts = Timestamp(10_000);

    let storable_kinds = [
        ("command", RowKind::Command, RowId::app_command("k.cmd")),
        (
            "symbol",
            RowKind::Symbol,
            RowId::catalog_entry("ex.a", "BTC"),
        ),
        ("add", RowKind::Add, RowId::add_plugin("acme.sma")),
        ("setting", RowKind::Setting, RowId::app_setting("grid")),
        ("workspace", RowKind::Workspace, RowId::workspace("/work")),
    ];
    for (case, kind, id) in storable_kinds {
        let sensitive_row = sample_row(id.clone(), kind, true);
        assert!(
            !file.record_row(&sensitive_row, ts).unwrap(),
            "{case} sensitive skipped"
        );
        let normal_row = sample_row(id, kind, false);
        assert!(
            file.record_row(&normal_row, ts).unwrap(),
            "{case} normal recorded"
        );
    }

    let non_storable_kinds = [
        ("intent", RowKind::Intent),
        ("provider", RowKind::Provider),
        ("provider search", RowKind::ProviderSearch),
        ("provider problem", RowKind::ProviderProblem),
        ("ask", RowKind::Ask),
        ("trust", RowKind::Trust),
    ];
    for (case, kind) in non_storable_kinds {
        // Use a storable RowId to verify RowKind itself is enforced independently.
        let forged = sample_row(RowId::app_command("forged"), kind, false);
        assert!(
            !file.record_row(&forged, ts).unwrap(),
            "{case} rejected by kind"
        );
    }

    let raw = fs::read_to_string(&path).unwrap();
    assert!(
        !raw.contains("forged"),
        "non-storable row kinds never persisted: {raw}"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_intent_that_opens_a_symbol_records_the_symbol() {
    let folder = empty_folder("palette-history-intent-symbol");
    let path = PaletteHistoryFile::beside(&folder.join("preferences.toml"));
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let entry = RowId::catalog_entry("ex.a", "BTC");
    let mut row = sample_row(RowId::intent("open btc 4h"), RowKind::Intent, false);
    row.action = PaletteAction::OpenCatalogEntry {
        plugin: "ex.a".into(),
        entry_id: "BTC".into(),
        timeframe: Some(0),
    };
    assert!(file.record_row(&row, Timestamp(10)).unwrap(), "recorded");
    assert!(file.history().get(&entry).is_some(), "under the entry's id");
    let raw = fs::read_to_string(&path).unwrap();
    assert!(!raw.contains("open btc"), "no typed text is saved: {raw}");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn record_row_never_persists_typed_query_text() {
    let folder = empty_folder("palette-history-no-query");
    let path = PaletteHistoryFile::beside(&folder.join("preferences.toml"));
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let cmds = sample_app_commands();
    let sources = Sources {
        app_commands: &cmds,
        ..Sources::default()
    };
    let secret_query = "reset view";
    let built = build_rows(
        None,
        secret_query,
        &QueryContext {
            sources: &sources,
            history: file.history(),
            intents: &NoIntents,
            now: Timestamp(10_000),
        },
    );
    let picked = built
        .rows
        .iter()
        .find(|row| row.id == RowId::app_command("view.reset"))
        .unwrap();
    assert!(file.record_row(picked, Timestamp(20_000)).unwrap());

    let raw = fs::read_to_string(&path).unwrap();
    assert!(
        !raw.contains(secret_query),
        "query text never persisted: {raw}"
    );
    assert_eq!(
        raw,
        "achart-palette-history 1\n1\t20000\tcmd:app:view.reset\n"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn disabling_via_settings_stops_recording_and_recent_while_clear_erases_disk() {
    let folder = empty_folder("palette-history-disable-clear");
    let path = PaletteHistoryFile::beside(&folder.join("preferences.toml"));
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let reset = RowId::app_command("view.reset");
    let other = RowId::app_command("view.zoom");
    let ts = Timestamp(30_000);
    assert!(file.record(&reset, Sensitivity::Normal, ts).unwrap());
    let before_raw = fs::read(&path).unwrap();

    file.apply_settings(&Settings::new().with(PALETTE_HISTORY_SETTING, false));
    assert!(!file.is_enabled());
    assert_eq!(
        file.history().frecency(&reset, ts),
        0,
        "disabled zeroes frecency"
    );

    let cmds = sample_app_commands();
    let sources = Sources {
        app_commands: &cmds,
        ..Sources::default()
    };
    let empty_query = build_rows(
        None,
        "",
        &QueryContext {
            sources: &sources,
            history: file.history(),
            intents: &NoIntents,
            now: ts,
        },
    );
    assert!(
        !empty_query
            .rows
            .iter()
            .any(|row| row.group == RowGroup::Recent),
        "disabled history hides Recent rows"
    );
    assert!(!file.record(&other, Sensitivity::Normal, ts).unwrap());
    assert!(
        !file
            .record_row(&sample_row(other, RowKind::Command, false), ts)
            .unwrap()
    );
    assert_eq!(
        fs::read(&path).unwrap(),
        before_raw,
        "disk untouched while disabled"
    );

    file.apply_settings(&Settings::new().with(PALETTE_HISTORY_SETTING, true));
    assert!(file.is_enabled());
    assert!(
        file.history().frecency(&reset, ts) > 0,
        "re-enabling restores frecency"
    );

    file.clear().unwrap();
    assert!(file.history().is_empty(), "clear empties memory");
    assert!(file.warnings().is_empty(), "clear clears warnings");
    assert!(!path.exists(), "clear removes file on disk");
    file.clear().unwrap();
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn clear_while_disabled_deletes_file_and_keeps_recording_off() {
    let folder = empty_folder("palette-history-clear-disabled");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(PALETTE_HISTORY_FILE);
    fs::write(&path, DAMAGED_HISTORY).unwrap();

    let mut file = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(file.history().len(), 1);
    assert_eq!(file.warnings().len(), 3);
    file.apply_settings(&Settings::new().with(PALETTE_HISTORY_SETTING, false));
    assert!(!file.is_enabled());

    file.clear().unwrap();
    assert!(!path.exists(), "clear removes file even while disabled");
    assert!(file.history().is_empty(), "clear empties memory");
    assert!(file.warnings().is_empty(), "clear drops warnings");
    assert!(!file.is_enabled(), "clear keeps recording disabled");
    assert!(
        !file
            .record(
                &RowId::app_command("view.zoom"),
                Sensitivity::Normal,
                Timestamp(900)
            )
            .unwrap(),
        "stays disabled after clear"
    );
    assert!(!path.exists(), "disabled record does not recreate file");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn remove_and_remove_plugin_persist_only_when_entries_change() {
    let folder = empty_folder("palette-history-remove");
    let path = PaletteHistoryFile::beside(&folder.join("preferences.toml"));
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let ts = Timestamp(40_000);

    assert!(!file.remove(&RowId::app_command("missing")).unwrap());
    assert!(!file.remove_plugin("acme.tools").unwrap());
    assert!(!path.exists(), "absent removals do not create file");

    let app = RowId::app_command("view.reset");
    let plug_cmd = RowId::plugin_command("acme.tools", "run");
    let plug_sym = RowId::catalog_entry("acme.tools", "BTC");
    let plug_add = RowId::add_plugin("acme.tools");
    let sibling = RowId::add_plugin("acme.tools.extra");
    for id in [&app, &plug_cmd, &plug_sym, &plug_add, &sibling] {
        assert!(file.record(id, Sensitivity::Normal, ts).unwrap());
    }

    assert!(file.remove_plugin("acme.tools").unwrap());
    assert!(
        !file.remove_plugin("acme.tools").unwrap(),
        "second removal is no-op"
    );
    assert!(file.remove(&app).unwrap());
    assert!(!file.remove(&app).unwrap(), "second id removal is no-op");

    let reopened = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(reopened.history().len(), 1);
    assert!(
        reopened.history().get(&sibling).is_some(),
        "sibling plugin kept"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn stale_writers_cannot_restore_cleared_recent_rows() {
    let folder = empty_folder("palette-history-clear-stale");
    let path = folder.join(PALETTE_HISTORY_FILE);
    let mut clearer = PaletteHistoryFile::open(&path).unwrap();
    let mut writer = PaletteHistoryFile::open(&path).unwrap();
    let old = RowId::app_command("old");
    let first = RowId::app_command("first");
    let second = RowId::app_command("second");
    let pick = Sensitivity::Normal;
    writer.record(&old, pick, Timestamp(1)).unwrap();
    let mut cloned = writer.clone();
    let mut opened = PaletteHistoryFile::open(&path).unwrap();

    clearer.clear().unwrap();
    assert!(!writer.remove(&old).unwrap());
    assert!(writer.history().is_empty());
    assert!(!path.exists());
    cloned.record(&first, pick, Timestamp(2)).unwrap();
    assert!(cloned.history().get(&old).is_none());
    opened.record(&second, pick, Timestamp(3)).unwrap();
    let saved = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(saved, opened);
    assert_eq!(saved.history().len(), 2);
    assert!(saved.history().get(&first).is_some());
    assert!(saved.history().get(&second).is_some());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn disabled_handle_purges_plugins_added_after_open() {
    let folder = empty_folder("palette-history-purge-stale");
    let path = folder.join(PALETTE_HISTORY_FILE);
    let mut disabled = PaletteHistoryFile::open(&path).unwrap();
    disabled.set_enabled(false);
    let mut writer = PaletteHistoryFile::empty(&path);
    let removed = RowId::add_plugin("a");
    let kept = RowId::add_plugin("b");
    let command = RowId::app_command("reset");
    for id in [&removed, &command] {
        writer
            .record(id, Sensitivity::Normal, Timestamp(1))
            .unwrap();
    }
    let mut cloned = writer.clone();
    let mut opened = PaletteHistoryFile::open(&path).unwrap();
    writer
        .record(&kept, Sensitivity::Normal, Timestamp(2))
        .unwrap();
    assert!(disabled.remove_plugin("a").unwrap());
    assert!(!disabled.is_enabled());
    assert!(disabled.history().get(&kept).is_some());
    assert!(cloned.remove(&command).unwrap());
    assert_eq!(cloned.history().len(), 1);
    opened
        .record(&command, Sensitivity::Normal, Timestamp(3))
        .unwrap();
    let saved = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(saved, opened);
    assert!(saved.history().get(&removed).is_none());
    assert!(saved.history().get(&kept).is_some());
    assert_eq!(saved.history().get(&command).unwrap().count, 1);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn safe_mode_reads_nothing_ignores_settings_and_never_modifies_disk() {
    let folder = empty_folder("palette-history-safe-mode");
    let path = PaletteHistoryFile::beside(&folder.join("preferences.toml"));
    let mut normal = PaletteHistoryFile::open(&path).unwrap();
    let cmd = RowId::app_command("view.reset");
    assert!(
        normal
            .record(&cmd, Sensitivity::Normal, Timestamp(100))
            .unwrap()
    );
    let disk_before = fs::read(&path).unwrap();

    let mut safe = PaletteHistoryFile::safe_mode(&path);
    assert_eq!(safe.path(), path);
    assert!(safe.is_safe_mode());
    assert!(!safe.is_enabled());
    assert!(safe.history().is_empty(), "safe mode reads none");
    assert!(safe.warnings().is_empty());

    safe.set_enabled(true);
    assert!(!safe.is_enabled(), "set_enabled stays off in safe mode");
    safe.apply_settings(&Settings::new().with(PALETTE_HISTORY_SETTING, true));
    assert!(!safe.is_enabled(), "apply_settings stays off in safe mode");

    assert!(
        !safe
            .record(&cmd, Sensitivity::Normal, Timestamp(200))
            .unwrap()
    );
    assert!(
        !safe
            .record_row(
                &sample_row(cmd.clone(), RowKind::Command, false),
                Timestamp(200)
            )
            .unwrap()
    );
    assert!(!safe.remove(&cmd).unwrap());
    assert!(!safe.remove_plugin("acme.tools").unwrap());
    safe.clear().unwrap();
    assert_eq!(
        fs::read(&path).unwrap(),
        disk_before,
        "safe mode never modifies disk"
    );

    // Safe mode also ignores corrupt or invalid UTF-8 files without failing.
    let corrupt_path = folder.join("corrupt-history");
    fs::write(&corrupt_path, [0xff, 0xfe, 0x00]).unwrap();
    let safe_corrupt = PaletteHistoryFile::safe_mode(&corrupt_path);
    assert!(safe_corrupt.history().is_empty());
    assert_eq!(fs::read(&corrupt_path).unwrap(), [0xff, 0xfe, 0x00]);
    fs::remove_dir_all(folder).unwrap();
}

const DAMAGED_HISTORY: &str = "\
achart-palette-history 1

2\t500\tcmd:app:view.reset
bad\t500\tcmd:app:broken
1\t500\tprovider:p.search:r1
1\t500\tcmd:app:view.reset
";

const DAMAGED_WITH_PLUGIN: &str = "\
achart-palette-history 1
2\t500\tcmd:app:view.reset
1\t400\tadd:acme.tools
bad\t500\tcmd:app:broken
";

#[test]
fn open_recovers_damaged_lines_until_next_record() {
    let folder = empty_folder("palette-history-warnings-record");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(PALETTE_HISTORY_FILE);
    fs::write(&path, DAMAGED_HISTORY).unwrap();

    let mut file = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(file.history().len(), 1, "kept valid entry");
    assert_eq!(
        file.warnings().len(),
        3,
        "reported malformed, provider and duplicate lines"
    );
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        DAMAGED_HISTORY,
        "open leaves file untouched"
    );

    assert!(
        file.record(
            &RowId::app_command("view.zoom"),
            Sensitivity::Normal,
            Timestamp(600)
        )
        .unwrap()
    );
    assert!(file.warnings().is_empty(), "save clears warnings");
    let reopened = PaletteHistoryFile::open(&path).unwrap();
    assert!(reopened.warnings().is_empty(), "rewritten file opens clean");
    assert_eq!(reopened.history().len(), 2);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn open_reports_overflow_eviction_warning_until_next_save() {
    let folder = empty_folder("palette-history-overflow-warning");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(PALETTE_HISTORY_FILE);
    let mut text = String::from("achart-palette-history 1\n");
    for i in 0..=MAX_HISTORY_ENTRIES {
        let _infallible = writeln!(text, "1\t{}\tcmd:app:c{i:03}", 1_000 + i);
    }
    fs::write(&path, text).unwrap();

    let mut file = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(file.history().len(), MAX_HISTORY_ENTRIES);
    assert_eq!(file.warnings().len(), 1);
    assert_eq!(file.warnings()[0].line, 0, "overflow warning uses line 0");
    assert!(
        file.record(
            &RowId::app_command("fresh"),
            Sensitivity::Normal,
            Timestamp(9_000)
        )
        .unwrap()
    );
    assert!(file.warnings().is_empty(), "save clears overflow warning");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn remove_remove_plugin_and_clear_drop_prior_warnings() {
    let folder = empty_folder("palette-history-warnings-mutations");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(PALETTE_HISTORY_FILE);

    fs::write(&path, DAMAGED_HISTORY).unwrap();
    let mut after_remove = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(after_remove.warnings().len(), 3);
    assert!(
        after_remove
            .remove(&RowId::app_command("view.reset"))
            .unwrap()
    );
    assert!(after_remove.warnings().is_empty(), "remove clears warnings");

    fs::write(
        &path,
        "achart-palette-history 1\n1\t500\tadd:acme.tools\nbad\t500\tcmd:app:x\n",
    )
    .unwrap();
    let mut after_plugin = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(after_plugin.warnings().len(), 1);
    assert!(after_plugin.remove_plugin("acme.tools").unwrap());
    assert!(
        after_plugin.warnings().is_empty(),
        "remove_plugin clears warnings"
    );

    fs::write(&path, DAMAGED_HISTORY).unwrap();
    let mut after_clear = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(after_clear.warnings().len(), 3);
    after_clear.clear().unwrap();
    assert!(after_clear.warnings().is_empty(), "clear clears warnings");
    assert!(!path.exists(), "clear deletes damaged file");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn open_rejects_corrupt_header_wrong_version_and_invalid_utf8() {
    let folder = empty_folder("palette-history-open-format-errors");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(PALETTE_HISTORY_FILE);

    let bad_headers = [("empty file", ""), ("wrong header", "not-a-history\n")];
    for (case, content) in bad_headers {
        fs::write(&path, content).unwrap();
        let err = PaletteHistoryFile::open(&path).unwrap_err();
        assert!(
            matches!(
                err,
                PaletteHistoryError::Format {
                    error: HistoryError::InvalidHeader,
                    ..
                }
            ),
            "{case}: {err:?}"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            content,
            "{case} leaves file alone"
        );
    }

    fs::write(&path, "achart-palette-history 99\n").unwrap();
    let version_err = PaletteHistoryFile::open(&path).unwrap_err();
    assert!(
        matches!(
            &version_err,
            PaletteHistoryError::Format { error: HistoryError::UnsupportedVersion(v), .. } if v == "99"
        ),
        "unsupported version: {version_err:?}"
    );

    fs::write(&path, [0xff, 0xfe]).unwrap();
    let utf8_err = PaletteHistoryFile::open(&path).unwrap_err();
    assert!(
        matches!(utf8_err, PaletteHistoryError::InvalidUtf8 { .. }),
        "{utf8_err:?}"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn open_rejects_oversized_and_io_errors_while_empty_carries_on() {
    let folder = empty_folder("palette-history-open-size-io");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(PALETTE_HISTORY_FILE);

    let limit = usize::try_from(PaletteHistoryFile::MAX_BYTES).unwrap();
    let mut at_limit = String::from("achart-palette-history 1\n");
    at_limit.push_str(&"\n".repeat(limit - at_limit.len()));
    assert_eq!(at_limit.len(), limit);
    fs::write(&path, &at_limit).unwrap();
    assert!(
        PaletteHistoryFile::open(&path)
            .unwrap()
            .history()
            .is_empty(),
        "exact MAX_BYTES opens"
    );

    let mut over_limit = at_limit;
    over_limit.push('\n');
    fs::write(&path, &over_limit).unwrap();
    let too_large = PaletteHistoryFile::open(&path).unwrap_err();
    assert!(
        matches!(too_large, PaletteHistoryError::TooLarge { .. }),
        "{too_large:?}"
    );

    // `empty` starts fresh without reading the damaged file on disk.
    let carried_on = PaletteHistoryFile::empty(&path);
    assert!(
        carried_on.history().is_empty() && carried_on.is_enabled() && !carried_on.is_safe_mode()
    );

    // Opening a directory fails with Io.
    let dir_path = folder.join("dir-history");
    fs::create_dir_all(&dir_path).unwrap();
    let io_err = PaletteHistoryFile::open(&dir_path).unwrap_err();
    assert!(
        matches!(io_err, PaletteHistoryError::Io { .. }),
        "{io_err:?}"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn save_enforces_size_limit_and_creates_parent_dirs() {
    let folder = empty_folder("palette-history-write-limit");
    let nested = folder.join("a").join("b").join(PALETTE_HISTORY_FILE);
    let mut file = PaletteHistoryFile::open(&nested).unwrap();

    // Check exact MAX_BYTES boundary on write: header + "1\t1\tws:" + payload + "\n".
    let limit = usize::try_from(PaletteHistoryFile::MAX_BYTES).unwrap();
    let fixed_len = "achart-palette-history 1\n1\t1\tws:\n".len();
    let exact_id = RowId::workspace(&"x".repeat(limit - fixed_len));
    let over_id = RowId::workspace(&"x".repeat(limit - fixed_len + 1));

    let too_large = file
        .record(&over_id, Sensitivity::Normal, Timestamp(1))
        .unwrap_err();
    assert!(
        matches!(too_large, PaletteHistoryError::TooLarge { .. }),
        "{too_large:?}"
    );
    assert!(
        file.history().is_empty(),
        "oversized record leaves memory unchanged"
    );
    assert!(!nested.exists(), "oversized record writes nothing");

    assert!(
        file.record(&exact_id, Sensitivity::Normal, Timestamp(1))
            .unwrap()
    );
    assert_eq!(
        fs::read(&nested).unwrap().len(),
        limit,
        "exact MAX_BYTES saves"
    );
    assert_eq!(PaletteHistoryFile::open(&nested).unwrap(), file);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn failed_write_and_clear_preserve_history_and_warnings() {
    let folder = empty_folder("palette-history-io-rollback");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(PALETTE_HISTORY_FILE);
    fs::write(&path, DAMAGED_WITH_PLUGIN).unwrap();

    let mut seeded = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(seeded.history().len(), 2);
    assert_eq!(seeded.warnings().len(), 1);
    let snapshot = seeded.clone();

    // Replace the file with a non-empty directory so reading and removing both fail with Io.
    fs::remove_file(&path).unwrap();
    fs::create_dir_all(path.join("keep")).unwrap();

    let record_err = seeded
        .record(
            &RowId::app_command("view.zoom"),
            Sensitivity::Normal,
            Timestamp(600),
        )
        .unwrap_err();
    assert!(
        matches!(record_err, PaletteHistoryError::Io { .. }),
        "{record_err:?}"
    );
    assert_eq!(seeded, snapshot, "failed record keeps history and warnings");

    let remove_err = seeded
        .remove(&RowId::app_command("view.reset"))
        .unwrap_err();
    assert!(
        matches!(remove_err, PaletteHistoryError::Io { .. }),
        "{remove_err:?}"
    );
    assert_eq!(seeded, snapshot, "failed remove keeps history and warnings");

    let plugin_err = seeded.remove_plugin("acme.tools").unwrap_err();
    assert!(
        matches!(plugin_err, PaletteHistoryError::Io { .. }),
        "{plugin_err:?}"
    );
    assert_eq!(
        seeded, snapshot,
        "failed remove_plugin keeps history and warnings"
    );

    let clear_err = seeded.clear().unwrap_err();
    assert!(
        matches!(clear_err, PaletteHistoryError::Io { .. }),
        "{clear_err:?}"
    );
    assert_eq!(seeded, snapshot, "failed clear keeps history and warnings");
    assert_eq!(
        file_names(&folder),
        [PALETTE_HISTORY_FILE],
        "no partial left behind"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[derive(Clone, Copy)]
enum ExpectedSaveError {
    UnsupportedVersion(&'static str),
    InvalidHeader,
    InvalidUtf8,
    TooLarge,
}

fn bad_disk_cases() -> Vec<(&'static str, Vec<u8>, ExpectedSaveError)> {
    let limit = usize::try_from(PaletteHistoryFile::MAX_BYTES).unwrap();
    let mut oversized = String::from("achart-palette-history 1\n");
    oversized.push_str(&"\n".repeat(limit - oversized.len() + 1));
    vec![
        (
            "v2 file",
            b"achart-palette-history 2\n1\t100\tcmd:app:future\n".to_vec(),
            ExpectedSaveError::UnsupportedVersion("2"),
        ),
        ("empty header", Vec::new(), ExpectedSaveError::InvalidHeader),
        (
            "invalid header",
            b"not-a-history\n".to_vec(),
            ExpectedSaveError::InvalidHeader,
        ),
        (
            "invalid UTF-8",
            vec![0xff, 0xfe, 0x00],
            ExpectedSaveError::InvalidUtf8,
        ),
        (
            "oversized file",
            oversized.into_bytes(),
            ExpectedSaveError::TooLarge,
        ),
    ]
}

fn assert_save_error(
    err: &PaletteHistoryError,
    expected: ExpectedSaveError,
    path: &Path,
    case: &str,
) {
    match expected {
        ExpectedSaveError::UnsupportedVersion(want) => assert!(
            matches!(
                err,
                PaletteHistoryError::Format {
                    path: err_path,
                    error: HistoryError::UnsupportedVersion(v),
                } if err_path == path && v == want
            ),
            "{case}: {err:?}"
        ),
        ExpectedSaveError::InvalidHeader => assert!(
            matches!(
                err,
                PaletteHistoryError::Format {
                    path: err_path,
                    error: HistoryError::InvalidHeader,
                } if err_path == path
            ),
            "{case}: {err:?}"
        ),
        ExpectedSaveError::InvalidUtf8 => assert!(
            matches!(
                err,
                PaletteHistoryError::InvalidUtf8 { path: err_path } if err_path == path
            ),
            "{case}: {err:?}"
        ),
        ExpectedSaveError::TooLarge => assert!(
            matches!(
                err,
                PaletteHistoryError::TooLarge { path: err_path } if err_path == path
            ),
            "{case}: {err:?}"
        ),
    }
}

#[test]
fn empty_handle_refuses_to_overwrite_unreadable_corrupt_or_newer_files() {
    let folder = empty_folder("palette-history-empty-guard");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(PALETTE_HISTORY_FILE);
    let cmd = RowId::app_command("view.reset");

    for (case, bytes, expected) in bad_disk_cases() {
        fs::write(&path, &bytes).unwrap();
        let mut file = PaletteHistoryFile::empty(&path);
        let err = file
            .record(&cmd, Sensitivity::Normal, Timestamp(100))
            .unwrap_err();
        assert_save_error(&err, expected, &path, case);
        assert!(file.history().is_empty(), "{case}: memory unchanged");
        assert!(file.warnings().is_empty(), "{case}: warnings unchanged");
        assert_eq!(fs::read(&path).unwrap(), bytes, "{case}: disk untouched");
        assert_eq!(
            file_names(&folder),
            [PALETTE_HISTORY_FILE],
            "{case}: no partials"
        );
    }

    // A valid v1 file (even with damaged body lines) is safe for `empty` to rewrite.
    fs::write(&path, DAMAGED_HISTORY).unwrap();
    let mut file = PaletteHistoryFile::empty(&path);
    assert!(
        file.record(&cmd, Sensitivity::Normal, Timestamp(200))
            .unwrap()
    );
    let reopened = PaletteHistoryFile::open(&path).unwrap();
    assert!(reopened.warnings().is_empty());
    assert_eq!(reopened, file);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn live_handle_refuses_to_overwrite_replaced_file_until_cleared() {
    let folder = empty_folder("palette-history-live-guard");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(PALETTE_HISTORY_FILE);
    fs::write(&path, DAMAGED_WITH_PLUGIN).unwrap();

    let mut file = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(file.history().len(), 2);
    assert_eq!(file.warnings().len(), 1);
    let snapshot = file.clone();
    let extra = RowId::app_command("view.zoom");
    let existing = RowId::app_command("view.reset");

    for (case, bytes, expected) in bad_disk_cases() {
        fs::write(&path, &bytes).unwrap();
        let record_err = file
            .record(&extra, Sensitivity::Normal, Timestamp(700))
            .unwrap_err();
        assert_save_error(&record_err, expected, &path, case);
        assert_eq!(file, snapshot, "{case}: record keeps history and warnings");

        let remove_err = file.remove(&existing).unwrap_err();
        assert_save_error(&remove_err, expected, &path, case);
        assert_eq!(file, snapshot, "{case}: remove keeps history and warnings");

        let plugin_err = file.remove_plugin("acme.tools").unwrap_err();
        assert_save_error(&plugin_err, expected, &path, case);
        assert_eq!(
            file, snapshot,
            "{case}: remove_plugin keeps history and warnings"
        );
        assert_eq!(fs::read(&path).unwrap(), bytes, "{case}: disk untouched");
        assert_eq!(
            file_names(&folder),
            [PALETTE_HISTORY_FILE],
            "{case}: no partials"
        );
    }

    // Explicit clear removes the blocked file so subsequent records succeed cleanly.
    fs::write(&path, "achart-palette-history 2\n").unwrap();
    file.clear().unwrap();
    assert!(!path.exists(), "clear removes blocked file");
    assert!(file.history().is_empty(), "clear empties memory");
    assert!(file.warnings().is_empty(), "clear drops warnings");
    assert!(
        file.record(&extra, Sensitivity::Normal, Timestamp(900))
            .unwrap()
    );
    let reopened = PaletteHistoryFile::open(&path).unwrap();
    assert!(reopened.warnings().is_empty());
    assert_eq!(reopened, file);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn errors_explain_themselves_and_expose_their_sources() {
    let path = PathBuf::from("data/palette-history");
    let cases = [
        (
            PaletteHistoryError::Io {
                path: path.clone(),
                error: io::Error::new(io::ErrorKind::PermissionDenied, "denied"),
            },
            "data/palette-history: denied",
            true,
        ),
        (
            PaletteHistoryError::TooLarge { path: path.clone() },
            "data/palette-history is larger than palette history can be (1048576 bytes)",
            false,
        ),
        (
            PaletteHistoryError::InvalidUtf8 { path: path.clone() },
            "data/palette-history isn't UTF-8",
            false,
        ),
        (
            PaletteHistoryError::Format {
                path,
                error: HistoryError::UnsupportedVersion("2".to_owned()),
            },
            "data/palette-history: unsupported palette history version `2`",
            true,
        ),
    ];
    for (error, expected, has_source) in cases {
        assert_eq!(error.to_string(), expected, "display for {error:?}");
        assert_eq!(error.source().is_some(), has_source, "source for {error:?}");
    }
}

fn run_concurrent_history_writer(path: &Path, barrier: &Barrier, tag: &str, steps: usize) -> usize {
    let mut file = PaletteHistoryFile::open(path).unwrap();
    barrier.wait();
    let mut ok = 0_usize;
    for step in 0..steps {
        let id = RowId::app_command(&format!("{tag}.{step}"));
        let ts = Timestamp(1_000 + i64::try_from(step).unwrap());
        match file.record(&id, Sensitivity::Normal, ts) {
            Ok(true) => ok += 1,
            Ok(false) => panic!("{tag} step {step} unexpectedly skipped"),
            #[cfg(windows)]
            Err(PaletteHistoryError::Io { error, .. }) if is_windows_sharing_error(&error) => {}
            Err(error) => panic!("{tag} step {step} failed: {error}"),
        }
    }
    ok
}

#[test]
fn concurrent_writers_and_reader_keep_file_valid_without_leaving_partials() {
    let folder = empty_folder("palette-history-concurrent");
    let path = PaletteHistoryFile::beside(&folder.join("preferences.toml"));
    let mut seed = PaletteHistoryFile::open(&path).unwrap();
    seed.record(
        &RowId::app_command("seed"),
        Sensitivity::Normal,
        Timestamp(1),
    )
    .unwrap();

    let barrier = Arc::new(Barrier::new(3));
    let done = Arc::new(AtomicBool::new(false));
    let first = {
        let (path, barrier) = (path.clone(), Arc::clone(&barrier));
        std::thread::spawn(move || run_concurrent_history_writer(&path, &barrier, "first", 30))
    };
    let second = {
        let (path, barrier) = (path.clone(), Arc::clone(&barrier));
        std::thread::spawn(move || run_concurrent_history_writer(&path, &barrier, "second", 30))
    };
    let reader = {
        let (path, barrier, done) = (path.clone(), Arc::clone(&barrier), Arc::clone(&done));
        std::thread::spawn(move || {
            barrier.wait();
            while !done.load(Ordering::Acquire) {
                match PaletteHistoryFile::open(&path) {
                    Ok(opened) => assert!(opened.warnings().is_empty(), "clean concurrent read"),
                    #[cfg(windows)]
                    Err(PaletteHistoryError::Io { error, .. })
                        if is_windows_sharing_error(&error) => {}
                    Err(error) => panic!("concurrent read failed: {error}"),
                }
            }
        })
    };

    let (first_ok, second_ok) = (first.join().unwrap(), second.join().unwrap());
    done.store(true, Ordering::Release);
    reader.join().unwrap();

    #[cfg(not(windows))]
    assert_eq!((first_ok, second_ok), (30, 30), "every unix save succeeds");
    #[cfg(windows)]
    assert!(first_ok > 0 && second_ok > 0, "both writers made progress");

    let reopened = PaletteHistoryFile::open(&path).unwrap();
    assert!(reopened.warnings().is_empty());
    assert_eq!(
        file_names(&folder),
        [PALETTE_HISTORY_FILE],
        "no partials left"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn debug_and_equality_are_deterministic_across_writes_and_line_endings() {
    let empty_debug = format!("{:?}", PaletteHistoryFile::empty(PALETTE_HISTORY_FILE));
    assert!(
        !empty_debug.contains(".partial"),
        "omits partials: {empty_debug}"
    );
    assert!(
        !empty_debug.contains(&std::process::id().to_string()),
        "omits pid: {empty_debug}"
    );

    let folder = empty_folder("palette-history-debug-eq");
    let path = PaletteHistoryFile::beside(&folder.join("preferences.toml"));
    let cmd = RowId::app_command("view.reset");

    let mut first = PaletteHistoryFile::open(&path).unwrap();
    first
        .record(&cmd, Sensitivity::Normal, Timestamp(500))
        .unwrap();
    let first_debug = format!("{first:?}");
    assert!(
        !first_debug.contains(".partial"),
        "omits partials after write: {first_debug}"
    );

    fs::remove_file(&path).unwrap();
    let mut second = PaletteHistoryFile::open(&path).unwrap();
    second
        .record(&cmd, Sensitivity::Normal, Timestamp(500))
        .unwrap();
    assert_eq!(second, first, "same state across separate writes");
    assert_eq!(format!("{second:?}"), first_debug, "deterministic Debug");

    let mut crlf = String::new();
    let _infallible = write!(
        crlf,
        "achart-palette-history 1\r\n1\t500\tcmd:app:view.reset\r\n"
    );
    fs::write(&path, crlf).unwrap();
    let from_crlf = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(from_crlf, first, "LF and CRLF open equal");
    assert_eq!(format!("{from_crlf:?}"), first_debug);

    assert_ne!(
        PaletteHistoryFile::empty(&path),
        PaletteHistoryFile::safe_mode(&path)
    );
    assert_ne!(
        PaletteHistoryFile::empty(&path),
        PaletteHistoryFile::empty(folder.join("other"))
    );
    fs::remove_dir_all(folder).unwrap();
}

fn stage(file: &mut PaletteHistoryFile, plugin: &str) -> Result<bool, PaletteHistoryError> {
    use achart_abi::catalog::{Entry, EntryKind, Page};
    let page = Page {
        entries: vec![Entry {
            id: "pair".into(),
            title: "BTC/USD".into(),
            detail: "Spot".into(),
            kind: EntryKind::Symbol("BTC".into()),
            settings: Settings::new(),
            timeframes: vec![],
        }],
        next: Some(vec![1, 2]),
    };
    file.record_symbol_page(plugin, &page, Timestamp(1))
}

#[test]
fn symbol_batches_survive_restart_and_obey_preferences() {
    let folder = empty_folder("palette-symbol-batch");
    let path = folder.join("custom.history");
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let cache = folder.join("custom.history.symbols");
    assert_eq!(file.symbol_index_path(), cache);
    assert!(stage(&mut file, "").is_err());
    assert!(!file.touch_symbol("a", "pair", Timestamp(3)).unwrap());
    assert!(!file.flush_symbols().unwrap());
    assert!(stage(&mut file, "a").unwrap());
    let staged = file.clone();
    assert_eq!(file, staged);
    assert!(file.touch_symbol("a", "pair", Timestamp(5)).unwrap());
    assert_ne!(file, staged, "only the symbol's last use changed");
    assert!(!cache.exists());
    let pending = file.clone();
    assert!(file.flush_symbols().unwrap());
    assert_ne!(file, pending, "only one handle saved the batch");
    assert!(!file.flush_symbols().unwrap());
    assert!(file.touch_symbol("a", "pair", Timestamp(7)).unwrap());
    assert!(!file.touch_symbol("a", "missing", Timestamp(8)).unwrap());
    let debug = format!("{file:?}");
    assert!(debug.contains("Symbols { entries: 1, dirty: true"));
    assert!(!debug.contains("BTC/USD"));
    assert!(file.flush_symbols().unwrap());
    assert_eq!(file_names(&folder), ["custom.history.symbols"]);
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    file.apply_settings(&Settings::new().with(PALETTE_HISTORY_SETTING, false));
    assert!(file.symbol_index().unwrap().is_none());
    assert!(!stage(&mut file, "b").unwrap());
    assert!(!file.touch_symbol("a", "pair", Timestamp(9)).unwrap());
    file.apply_settings(&Settings::new());
    let index = file.symbol_index().unwrap().unwrap();
    assert_eq!(index.entries().len(), 1);
    assert_eq!(index.get("a", "pair").unwrap().1, Timestamp(7));
    assert!(stage(&mut file, "b").unwrap());
    file.set_enabled(false);
    assert!(file.symbol_index().unwrap().is_none());
    assert!(!file.flush_symbols().unwrap());
    assert!(file.remove_plugin("a").unwrap());
    let mut disk = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(disk.symbol_index().unwrap().unwrap().entries().len(), 0);
    file.set_enabled(true);
    assert!(file.flush_symbols().unwrap());
    let mut disk = PaletteHistoryFile::open(&path).unwrap();
    let index = disk.symbol_index().unwrap().unwrap();
    assert!(index.get("a", "pair").is_none());
    assert!(index.get("b", "pair").is_some());
    let mut remover = PaletteHistoryFile::open(&path).unwrap();
    assert!(remover.remove_plugin("b").unwrap());
    let mut disk = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(disk.symbol_index().unwrap().unwrap().entries().len(), 0);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn damaged_cache_blocks_updates_but_safe_mode_skips_it_and_clear_resets_it() {
    let folder = empty_folder("palette-symbol-guard");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(PALETTE_HISTORY_FILE);
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let cache = file.symbol_index_path();
    stage(&mut file, "a").unwrap();
    for bytes in [
        b"ASI\x02\0\0".to_vec(),
        vec![0xff],
        vec![0; achart_palette::MAX_SYMBOL_INDEX_BYTES + 1],
    ] {
        fs::write(&cache, &bytes).unwrap();
        let mut fresh = PaletteHistoryFile::open(&path).unwrap();
        assert!(fresh.symbol_index().is_err());
        assert!(stage(&mut fresh, "b").is_err());
        assert!(file.flush_symbols().is_err());
        let mut safe = PaletteHistoryFile::safe_mode(&path);
        safe.set_enabled(true);
        assert!(safe.symbol_index().unwrap().is_none());
        assert!(!stage(&mut safe, "a").unwrap());
        assert!(!safe.touch_symbol("a", "pair", Timestamp(2)).unwrap());
        assert!(!safe.remove_plugin("a").unwrap());
        assert!(!safe.flush_symbols().unwrap());
        safe.clear().unwrap();
        assert_eq!(fs::read(&cache).unwrap(), bytes);
    }
    file.set_enabled(false);
    file.clear().unwrap();
    assert!(!cache.exists());
    file.set_enabled(true);
    assert!(!file.flush_symbols().unwrap());
    assert_eq!(file.symbol_index().unwrap().unwrap().entries().len(), 0);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn partial_failures_keep_successful_deletions_and_report_both_paths() {
    let folder = empty_folder("palette-symbol-partial");
    let path = folder.join(PALETTE_HISTORY_FILE);
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let cache = file.symbol_index_path();
    let id = RowId::add_plugin("a");
    file.record(&id, Sensitivity::Normal, Timestamp(1)).unwrap();
    stage(&mut file, "a").unwrap();
    let mut stale = file.clone();
    fs::create_dir(&cache).unwrap();
    assert!(file.flush_symbols().is_err());
    assert!(file.remove_plugin("a").is_err());
    assert!(file.history().is_empty());
    assert!(
        PaletteHistoryFile::open(&path)
            .unwrap()
            .history()
            .is_empty()
    );
    let other = RowId::app_command("other");
    stale
        .record(&other, Sensitivity::Normal, Timestamp(2))
        .unwrap();
    assert!(stale.history().get(&id).is_none());
    assert!(file.clear().is_err());
    assert!(!path.exists());
    assert!(!stale.remove(&other).unwrap());
    assert!(!path.exists());
    fs::create_dir(&path).unwrap();
    let error = file.clear().unwrap_err();
    assert!(matches!(error, PaletteHistoryError::Both { .. }));
    assert!(error.to_string().contains("palette-history.symbols"));
    assert!(error.source().is_some());
    fs::remove_dir(&cache).unwrap();
    assert!(file.flush_symbols().unwrap());
    assert_eq!(file.symbol_index().unwrap().unwrap().entries().len(), 0);
    stage(&mut file, "b").unwrap();
    assert!(file.clear().is_err());
    assert!(!cache.exists());
    assert!(!file.flush_symbols().unwrap());
    assert_eq!(file.symbol_index().unwrap().unwrap().entries().len(), 0);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn stale_flush_cannot_restore_cleared_or_removed_symbols() {
    let folder = empty_folder("palette-symbol-stale");
    let path = folder.join(PALETTE_HISTORY_FILE);
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    stage(&mut file, "a").unwrap();
    file.flush_symbols().unwrap();
    let mut stale = file.clone();
    stage(&mut stale, "b").unwrap();
    file.remove_plugin("a").unwrap();
    assert!(stale.flush_symbols().is_err());
    assert!(
        stale
            .symbol_index()
            .unwrap()
            .unwrap()
            .get("a", "pair")
            .is_none()
    );
    stage(&mut stale, "b").unwrap();
    file.clear().unwrap();
    assert!(stale.flush_symbols().is_err());
    assert_eq!(stale.symbol_index().unwrap().unwrap().entries().len(), 0);
    assert!(!file.symbol_index_path().exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn clearing_invalidates_batches_staged_before_the_first_file() {
    let folder = empty_folder("palette-symbol-first-clear");
    let path = folder.join(PALETTE_HISTORY_FILE);
    let mut writer = PaletteHistoryFile::open(&path).unwrap();
    let mut other = PaletteHistoryFile::open(&path).unwrap();
    let mut separate = PaletteHistoryFile::open(folder.join("other")).unwrap();
    stage(&mut writer, "a").unwrap();
    stage(&mut other, "a").unwrap();
    stage(&mut separate, "a").unwrap();
    let mut cloned = writer.clone();
    writer.flush_symbols().unwrap();
    writer.clear().unwrap();
    for file in [&mut cloned, &mut other] {
        assert!(file.flush_symbols().is_err());
        assert_eq!(file.symbol_index().unwrap().unwrap().entries().len(), 0);
        assert!(!file.flush_symbols().unwrap());
    }
    assert!(!writer.symbol_index_path().exists());
    assert!(separate.flush_symbols().unwrap());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn removing_a_plugin_invalidates_pending_pages_even_without_a_cache_file() {
    let folder = empty_folder("palette-symbol-first-remove");
    let path = folder.join(PALETTE_HISTORY_FILE);
    let mut writer = PaletteHistoryFile::open(&path).unwrap();
    let mut other = PaletteHistoryFile::open(&path).unwrap();
    stage(&mut writer, "a").unwrap();
    stage(&mut writer, "b").unwrap();
    let mut stale = writer.clone();
    stage(&mut other, "a").unwrap();
    other.set_enabled(false);
    assert!(writer.remove_plugin("a").unwrap());
    // A second purge must not make an older snapshot current again.
    assert!(stale.remove_plugin("b").unwrap());
    assert!(stale.flush_symbols().is_err());
    assert!(!other.flush_symbols().unwrap());
    other.set_enabled(true);
    assert!(!other.touch_symbol("a", "pair", Timestamp(3)).unwrap());
    assert!(writer.flush_symbols().is_err());
    assert!(!writer.symbol_index_path().exists());
    assert!(stage(&mut writer, "c").unwrap());
    assert!(writer.flush_symbols().unwrap());
    assert_eq!(writer.symbol_index().unwrap().unwrap().entries().len(), 1);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn recent_symbol_use_is_staged_only_after_an_eligible_pick() {
    let folder = empty_folder("recent-symbol-use");
    let path = folder.join(PALETTE_HISTORY_FILE);
    let id = RowId::catalog_entry("a", "pair");
    let mut writer = PaletteHistoryFile::open(&path).unwrap();
    stage(&mut writer, "a").unwrap();
    stage(&mut writer, "b").unwrap();
    assert!(writer.flush_symbols().unwrap());
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    assert!(
        !file
            .record(&id, Sensitivity::Sensitive, Timestamp(2))
            .unwrap()
    );
    file.set_enabled(false);
    assert!(!file.record(&id, Sensitivity::Normal, Timestamp(3)).unwrap());
    file.set_enabled(true);
    assert!(file.symbols.is_none());
    let mut safe = PaletteHistoryFile::safe_mode(&path);
    assert!(!safe.record(&id, Sensitivity::Normal, Timestamp(4)).unwrap());
    assert!(safe.symbols.is_none());

    assert!(file.record(&id, Sensitivity::Normal, Timestamp(5)).unwrap());
    let mut disk = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(disk.history().get(&id).unwrap().count, 1);
    let index = disk.symbol_index().unwrap().unwrap();
    assert_eq!(index.get("a", "pair").unwrap().1, Timestamp(1));
    assert!(file.flush_symbols().unwrap());
    let mut disk = PaletteHistoryFile::open(&path).unwrap();
    let index = disk.symbol_index().unwrap().unwrap();
    assert_eq!(index.get("a", "pair").unwrap().1, Timestamp(5));
    assert_eq!(index.get("b", "pair").unwrap().1, Timestamp(1));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn recent_picks_survive_missing_and_damaged_symbol_files() {
    let folder = empty_folder("recent-symbol-unavailable");
    let path = folder.join(PALETTE_HISTORY_FILE);
    let id = RowId::catalog_entry("a", "pair");
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let cache = file.symbol_index_path();
    assert!(file.record(&id, Sensitivity::Normal, Timestamp(2)).unwrap());
    assert!(file.symbols.is_none());
    assert!(!file.flush_symbols().unwrap());
    assert!(!cache.exists());

    fs::write(&cache, b"broken").unwrap();
    assert!(file.record(&id, Sensitivity::Normal, Timestamp(3)).unwrap());
    assert!(!file.flush_symbols().unwrap());
    assert_eq!(fs::read(&cache).unwrap(), b"broken");
    let disk = PaletteHistoryFile::open(&path).unwrap();
    assert_eq!(disk.history().get(&id).unwrap().count, 2);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn failed_recent_save_leaves_symbol_activity_unchanged() {
    let folder = empty_folder("recent-symbol-failed-save");
    let path = folder.join(PALETTE_HISTORY_FILE);
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    stage(&mut file, "a").unwrap();
    assert!(file.flush_symbols().unwrap());
    fs::create_dir(&path).unwrap();
    let id = RowId::catalog_entry("a", "pair");
    assert!(file.record(&id, Sensitivity::Normal, Timestamp(6)).is_err());
    assert!(!file.flush_symbols().unwrap());
    let index = file.symbol_index().unwrap().unwrap();
    assert_eq!(index.get("a", "pair").unwrap().1, Timestamp(1));
    fs::remove_dir_all(folder).unwrap();
}

fn catalog_sources(folder: &Path) -> (crate::Host, crate::PaletteSources) {
    use crate::host::tests::{host, wasm};
    use crate::keymap::{Keymap, Platform};
    let mut host = host(folder);
    host.load_plugin(&wasm("achart-test-plugin-catalog"), &[])
        .unwrap();
    let mut sources = crate::PaletteSources::commands(
        &host,
        &achart_host::Commands::default(),
        &Keymap::default(),
        Platform::Windows,
    );
    let plugin = sources.add_plugins.first_mut().unwrap();
    plugin.name = "Exchange".into();
    plugin.bundled = true;
    plugin.installed_at = Timestamp(42);
    (host, sources)
}

#[test]
fn local_search_uses_loaded_catalogs_without_starting_them() {
    let folder = empty_folder("palette-index-search");
    let (host, mut sources) = catalog_sources(&folder);
    let path = folder.join("history");
    let mut file = PaletteHistoryFile::empty(&path);
    stage(&mut file, "test.catalog").unwrap();
    stage(&mut file, "missing").unwrap();
    file.flush_symbols().unwrap();
    let mut file = PaletteHistoryFile::open(&path).unwrap();
    let mut catalog = file.palette_catalog(&host, &sources).unwrap();
    let entries = catalog.entries(&file, None, &[]);
    assert_eq!(entries.len(), 1);
    assert_eq!(&entries[0].manifest, host.manifest("test.catalog").unwrap());
    let rows = build_rows(
        None,
        "btc",
        &QueryContext {
            sources: &Sources {
                catalog_entries: entries,
                ..sources.sources()
            },
            history: file.history(),
            intents: &NoIntents,
            now: Timestamp(50),
        },
    );
    let row = &rows.rows[rows.default_enter.unwrap()];
    assert_eq!(
        row.origin,
        RowOrigin::Plugin {
            id: "test.catalog".into(),
            name: "Exchange".into(),
            bundled: true,
            installed_at: Timestamp(42),
        }
    );
    assert_eq!(
        row.action,
        PaletteAction::OpenCatalogEntry {
            plugin: "test.catalog".into(),
            entry_id: "pair".into(),
            timeframe: None,
        }
    );
    assert_eq!(host.open_catalogs().count(), 0);
    sources.add_plugins[0].manifest.permissions.clear();
    assert!(
        file.palette_catalog(&host, &sources)
            .unwrap()
            .entries(&file, None, &[])
            .is_empty()
    );
    sources.add_plugins.clear();
    assert!(
        file.palette_catalog(&host, &sources)
            .unwrap()
            .entries(&file, None, &[])
            .is_empty()
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn live_results_shadow_one_key_and_survive_history_changes() {
    use achart_abi::palette::Scope;
    let folder = empty_folder("palette-index-live");
    let (host, sources) = catalog_sources(&folder);
    let path = folder.join("history");
    let mut file = PaletteHistoryFile::empty(&path);
    stage(&mut file, "test.catalog").unwrap();
    file.flush_symbols().unwrap();
    let mut catalog = file.palette_catalog(&host, &sources).unwrap();
    assert_eq!(format!("{catalog:?}"), "PaletteCatalog { indexed: 1, .. }");
    let mut fresh = catalog.entries(&file, None, &[])[0].clone();
    fresh.entry.title = "New title".into();
    let mut other = fresh.clone();
    other.plugin_id = "other".into();
    let mut second = fresh.clone();
    second.entry.id = "second".into();
    let repeated = [fresh.clone(), fresh.clone(), other.clone(), other.clone()];
    assert_eq!(
        catalog.entries(&file, None, &repeated),
        [fresh.clone(), other.clone()]
    );
    let live = [fresh, other, second];
    assert_eq!(catalog.entries(&file, None, &live), live);
    assert_eq!(catalog.entries(&file, None, &live), live);
    assert_eq!(catalog.entries(&file, None, &[])[0].entry.title, "BTC/USD");
    let direct = &live[1..];
    assert_eq!(catalog.entries(&file, Some(Scope::Symbols), direct), direct);
    assert_eq!(catalog.entries(&file, None, direct).len(), 3);
    file.set_enabled(false);
    assert_eq!(catalog.entries(&file, None, direct), direct);
    assert!(
        file.palette_catalog(&host, &sources)
            .unwrap()
            .entries(&file, None, &[])
            .is_empty()
    );
    file.set_enabled(true);
    assert_eq!(catalog.entries(&file, None, &[]).len(), 1);
    PaletteHistoryFile::empty(&path).clear().unwrap();
    assert_eq!(catalog.entries(&file, None, direct), direct);
    file.symbol_index().unwrap();
    assert!(catalog.entries(&file, None, &[]).is_empty());
    fs::write(file.symbol_index_path(), b"broken").unwrap();
    let mut safe = PaletteHistoryFile::safe_mode(&path);
    assert_eq!(
        safe.palette_catalog(&host, &sources)
            .unwrap()
            .entries(&safe, None, direct),
        direct
    );
    fs::remove_dir_all(folder).unwrap();
}
