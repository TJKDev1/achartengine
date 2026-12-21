use achart_abi::settings_schema::ToSchema;
use std::fs;

use achart_abi::{Setting, Settings};
use achart_host::settings_schema::{StaticField, StaticGroup, StaticSettingsSchema};

use super::*;
use crate::keymap::{CommandRef, chord_from_text};
use crate::tests::empty_folder;
use achart_workspace::share::DefaultsVariant;

const APP: StaticSettingsSchema = StaticSettingsSchema::new(&[
    crate::APPEARANCE,
    StaticGroup::inputs("Chart", &[StaticField::bool("grid", "Grid", true)]),
]);

const SMA: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[StaticField::int("period", "Period", 20, 1..=500, 1)],
)]);

#[test]
fn a_missing_file_gives_the_defaults() {
    let folder = empty_folder("prefs-missing");
    let preferences = Preferences::open(folder.join("preferences.toml")).unwrap();
    let app = APP.to_schema();
    assert_eq!(preferences.app(&app), app.defaults());
    assert_eq!(
        preferences.plugin("achart.sma", &SMA.to_schema()),
        SMA.to_schema().defaults()
    );
    assert!(preferences.keys().is_empty());
    assert!(!folder.exists(), "opening creates nothing");
}

#[test]
fn changes_are_saved_and_read_back() {
    let folder = empty_folder("prefs-saved");
    let path = folder.join("nested").join("preferences.toml");
    let (app, sma) = (APP.to_schema(), SMA.to_schema());
    let mut preferences = Preferences::open(&path).unwrap();
    let light = app.defaults().with("mode", "light");
    preferences.set_app(&app, light.clone()).unwrap();
    let period = Settings::new().with("period", 50_i64);
    preferences
        .set_plugin("achart.sma", &sma, period.clone())
        .unwrap();
    let mut keys = KeyOverrides::new();
    keys.set(
        chord_from_text("control+t").unwrap(),
        Some(CommandRef {
            owner: Owner::App,
            command: "toggle-theme".into(),
        }),
    );
    preferences.set_keys(keys.clone()).unwrap();

    let reopened = Preferences::open(&path).unwrap();
    assert_eq!(reopened, preferences);
    assert_eq!(reopened.path(), path);
    assert_eq!(reopened.app(&app), light);
    assert_eq!(reopened.plugin("achart.sma", &sma), period);
    assert_eq!(reopened.keys(), &keys);
    assert_eq!(
        file_names(&folder.join("nested")),
        ["preferences.toml"],
        "no partial files stay behind"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn settings_that_dont_fit_are_refused_and_nothing_changes() {
    let folder = empty_folder("prefs-invalid");
    let path = folder.join("preferences.toml");
    let (app, sma) = (APP.to_schema(), SMA.to_schema());
    let mut preferences = Preferences::open(&path).unwrap();
    let too_long = Settings::new().with("period", 501_i64);
    assert!(matches!(
        preferences.set_plugin("achart.sma", &sma, too_long),
        Err(PreferencesError::Invalid(_))
    ));
    let unknown_mode = app.defaults().with("mode", "sepia");
    assert!(matches!(
        preferences.set_app(&app, unknown_mode),
        Err(PreferencesError::Invalid(_))
    ));
    assert_eq!(preferences, Preferences::empty(&path));
    assert!(!path.exists());
}

/// Settings no page shows: a list of plugin ids, kept apart from [`APP`].
const PINS: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Picker",
    &[StaticField::text("picker.pinned", "Pinned", "")],
)]);

/// The `[app]` lines of the file at `path`, in the order the file holds them.
fn app_lines(path: &Path) -> Vec<String> {
    let text = fs::read_to_string(path).unwrap();
    text.lines()
        .skip_while(|line| *line != "[app]")
        .skip(1)
        .take_while(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

#[test]
fn one_app_setting_is_written_alone_and_reset_alone() {
    let folder = empty_folder("prefs-one-value");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, "version = 1\n[app]\nnewer = 3\nmode = \"dark\"\n").unwrap();
    let (app, pins) = (APP.to_schema(), PINS.to_schema());
    let mut preferences = Preferences::open(&path).unwrap();
    preferences
        .set_app_value(&pins, "picker.pinned", "src.kraken")
        .unwrap();
    assert_eq!(
        app_lines(&path),
        [
            "mode = \"dark\"",
            "newer = 3",
            "\"picker.pinned\" = \"src.kraken\""
        ],
        "a set writes no defaults and keeps a newer version's setting"
    );
    assert_eq!(
        preferences.app(&pins).str("picker.pinned"),
        Ok("src.kraken"),
        "a set is read back at once"
    );
    let reopened = Preferences::open(&path).unwrap();
    assert_eq!(
        reopened.app(&pins).str("picker.pinned"),
        Ok("src.kraken"),
        "a set reads back from the file"
    );
    assert_eq!(
        preferences.app(&app).str("mode"),
        Ok("dark"),
        "a set leaves the other settings"
    );

    preferences.set_app_value(&app, "mode", "system").unwrap();
    assert!(
        app_lines(&path).contains(&"mode = \"system\"".to_owned()),
        "a default the user picks is saved"
    );
    preferences.reset_app_value("mode").unwrap();
    assert_eq!(
        app_lines(&path),
        ["newer = 3", "\"picker.pinned\" = \"src.kraken\""],
        "a reset takes out only its setting"
    );
    assert_eq!(
        preferences.app(&app).str("mode"),
        Ok("system"),
        "a reset setting reads as its default"
    );
    preferences.reset_app_value("newer").unwrap();
    assert_eq!(
        app_lines(&path),
        ["\"picker.pinned\" = \"src.kraken\""],
        "a reset takes out a setting no schema has"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_set_or_reset_that_changes_nothing_writes_nothing() {
    let folder = empty_folder("prefs-one-value-same");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    let initial = "# untouched\nversion = 1\n[app]\n\"picker.pinned\" = \"src.kraken\"\n";
    fs::write(&path, initial).unwrap();
    let pins = PINS.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    preferences.reset_app_value("mode").unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        initial,
        "a reset of what isn't saved writes nothing"
    );
    preferences
        .set_app_value(&pins, "picker.pinned", "src.kraken")
        .unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        initial,
        "a set of the value saved writes nothing"
    );
    preferences
        .set_app_value(&pins, "picker.pinned", "src.sample")
        .unwrap();
    assert_eq!(
        app_lines(&path),
        ["\"picker.pinned\" = \"src.sample\""],
        "a set of another value writes"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_value_that_isnt_a_field_or_doesnt_fit_is_refused() {
    let folder = empty_folder("prefs-one-value-invalid");
    let path = folder.join("preferences.toml");
    let app = APP.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    for (name, value, problem) in [
        ("mode", Setting::from("sepia"), Problem::NotAnOption),
        ("old", Setting::from(1_i64), Problem::Unknown),
    ] {
        let Err(PreferencesError::Invalid(invalid)) = preferences.set_app_value(&app, name, value)
        else {
            panic!("{name} was saved");
        };
        assert_eq!(
            invalid.invalid,
            [InvalidSetting {
                name: name.into(),
                problem
            }],
            "{name} is refused for what's wrong with it"
        );
    }
    assert_eq!(
        preferences,
        Preferences::empty(&path),
        "a refused value changes nothing"
    );
    assert!(!path.exists(), "a refused value writes nothing");
}

#[test]
fn set_app_keeps_the_settings_of_other_schemas() {
    let folder = empty_folder("prefs-other-schema");
    let path = folder.join("preferences.toml");
    let (app, pins) = (APP.to_schema(), PINS.to_schema());
    let mut preferences = Preferences::open(&path).unwrap();
    preferences
        .set_app_value(&pins, "picker.pinned", "a b")
        .unwrap();
    preferences
        .set_app(&app, app.defaults().with("grid", false))
        .unwrap();
    assert_eq!(
        preferences.app(&pins).str("picker.pinned"),
        Ok("a b"),
        "set_app keeps another schema's setting"
    );
    assert_eq!(
        preferences.app(&app).bool("grid"),
        Ok(false),
        "set_app saves its own"
    );
    let pages = preferences.pages(&app, []);
    assert!(
        pages[0]
            .form
            .sections
            .iter()
            .flat_map(|section| &section.entries)
            .all(|entry| entry.field.name != "picker.pinned"),
        "a schema the app doesn't pass to pages isn't shown"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn set_app_replaces_the_saved_settings_of_its_schema() {
    let folder = empty_folder("prefs-same-schema");
    let path = folder.join("preferences.toml");
    let app = APP.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    preferences.set_app_value(&app, "mode", "dark").unwrap();
    preferences
        .set_app(&app, app.defaults().with("mode", "light"))
        .unwrap();
    assert_eq!(
        preferences.app(&app).str("mode"),
        Ok("light"),
        "the new value wins over the saved one"
    );
    assert_eq!(
        Preferences::open(&path).unwrap().app(&app).str("mode"),
        Ok("light"),
        "and is what the file holds"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn saved_values_that_no_longer_fit_fall_back_to_defaults() {
    let folder = empty_folder("prefs-stale");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    let text = "version = 1\n[app]\nmode = \"sepia\"\ngrid = false\nold = 1\n\
                [plugin.\"achart.sma\"]\nperiod = \"twenty\"\n";
    fs::write(&path, text).unwrap();
    let preferences = Preferences::open(&path).unwrap();
    let app = preferences.app(&APP.to_schema());
    assert_eq!(app.get("mode"), Some(&Setting::Str("system".into())));
    assert_eq!(app.get("grid"), Some(&Setting::Bool(false)));
    assert_eq!(app.get("old"), None, "unknown settings are dropped");
    assert_eq!(
        preferences.plugin("achart.sma", &SMA.to_schema()),
        SMA.to_schema().defaults()
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_damaged_line_is_reported_and_the_rest_kept_until_the_next_save() {
    let folder = empty_folder("prefs-damaged");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, "version = 1\n[app]\ntheme = dark\ngrid = false\n").unwrap();
    let mut preferences = Preferences::open(&path).unwrap();
    assert_eq!(
        preferences.damaged_lines(),
        [DamagedLine {
            line: 3,
            expected: "`name = value`"
        }]
    );
    let app = APP.to_schema();
    let read = preferences.app(&app);
    assert_eq!(
        read.get("grid"),
        Some(&Setting::Bool(false)),
        "the rest is kept"
    );
    preferences.set_app(&app, read).unwrap();
    assert_eq!(preferences.damaged_lines(), []);
    let reopened = Preferences::open(&path).unwrap();
    assert_eq!(reopened.damaged_lines(), []);
    assert_eq!(reopened.app(&app).get("grid"), Some(&Setting::Bool(false)));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn another_version_or_a_huge_file_is_refused_and_left_alone() {
    let folder = empty_folder("prefs-refused");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, "version = 3\n").unwrap();
    let error = Preferences::open(&path).unwrap_err();
    assert!(
        matches!(error, PreferencesError::Version { line: 1, .. }),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "{} line 1: expected `version = 1` or `version = 2`, so another version of the app wrote it",
            path.display()
        )
    );
    assert!(std::error::Error::source(&error).is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), "version = 3\n");

    let limit = usize::try_from(Preferences::MAX_BYTES).unwrap();
    let mut text = String::from("version = 1\n");
    text.push_str(&"#".repeat(limit - text.len()));
    fs::write(&path, &text).unwrap();
    assert!(Preferences::open(&path).is_ok(), "the limit itself reads");
    text.push('#');
    fs::write(&path, &text).unwrap();
    let error = Preferences::open(&path).unwrap_err();
    assert!(
        matches!(error, PreferencesError::TooLarge { .. }),
        "{error:?}"
    );
    assert!(error.to_string().contains("1048576 bytes"), "{error}");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn keys_and_ids_the_file_cant_hold_are_refused() {
    let folder = empty_folder("prefs-unwritable");
    let path = folder.join("preferences.toml");
    let mut preferences = Preferences::empty(&path);
    let upper = Chord {
        modifiers: achart_draw::input::Modifiers::SHIFT,
        primary: false,
        key: achart_host::ChordKey::Character("K".into()),
    };
    let primary_control = Chord {
        modifiers: achart_draw::input::Modifiers::CONTROL,
        primary: true,
        key: achart_host::ChordKey::Character("k".into()),
    };
    for refused in [upper, primary_control] {
        let mut keys = KeyOverrides::new();
        keys.set(refused.clone(), None);
        let error = preferences.set_keys(keys).unwrap_err();
        assert!(
            matches!(&error, PreferencesError::InvalidChord(chord) if *chord == refused),
            "{error:?}"
        );
    }
    for command in [
        CommandRef {
            owner: Owner::App,
            command: "Bad".into(),
        },
        CommandRef {
            owner: Owner::Plugin("my plugin".into()),
            command: "mark".into(),
        },
    ] {
        let mut keys = KeyOverrides::new();
        keys.set(chord_from_text("k").unwrap(), Some(command.clone()));
        let error = preferences.set_keys(keys).unwrap_err();
        assert!(
            matches!(error, PreferencesError::InvalidId(_)),
            "{command:?}: {error:?}"
        );
    }
    let sma = SMA.to_schema();
    let error = preferences
        .set_plugin("My Plugin", &sma, sma.defaults())
        .unwrap_err();
    assert!(matches!(error, PreferencesError::InvalidId(_)), "{error:?}");
    assert_eq!(
        error.to_string(),
        "\"My Plugin\" isn't a plugin or command id"
    );
    assert!(std::error::Error::source(&error).is_none());
    assert!(!path.exists(), "nothing was saved");
}

#[test]
fn a_file_that_cant_be_read_or_written_is_an_io_error() {
    let folder = empty_folder("prefs-io");
    fs::create_dir_all(folder.join("preferences.toml")).unwrap();
    // The path is a folder, so reading it fails, and so does renaming a file over it.
    let error = Preferences::open(folder.join("preferences.toml")).unwrap_err();
    assert!(matches!(error, PreferencesError::Io { .. }), "{error:?}");
    assert!(std::error::Error::source(&error).is_some());
    let mut preferences = Preferences::empty(folder.join("preferences.toml"));
    let error = preferences.reset_app_value("mode").unwrap_err();
    assert!(
        matches!(error, PreferencesError::Io { .. }),
        "unreadable file fails even a no-op reset: {error:?}"
    );
    let error = preferences.set_keys(KeyOverrides::new()).unwrap_err();
    assert!(error.to_string().contains("preferences.toml"), "{error}");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn pages_list_the_app_then_each_plugin_by_id() {
    let folder = empty_folder("prefs-pages");
    let mut preferences = Preferences::empty(folder.join("preferences.toml"));
    let (app, sma) = (APP.to_schema(), SMA.to_schema());
    preferences
        .set_plugin("b.sma", &sma, Settings::new().with("period", 9_i64))
        .unwrap();
    let pages = preferences.pages(&app, [("b.sma", &sma), ("a.sma", &sma)]);
    let owners: Vec<_> = pages.iter().map(|page| page.owner.clone()).collect();
    assert_eq!(
        owners,
        [
            Owner::App,
            Owner::Plugin("a.sma".into()),
            Owner::Plugin("b.sma".into())
        ]
    );
    let value = |page: &SettingsPage<'_>| {
        page.form
            .sections
            .first()
            .and_then(|section| section.entries.first())
            .map(|entry| entry.value.clone())
    };
    let values: Vec<_> = pages.iter().map(value).collect();
    assert_eq!(
        values,
        [
            Some(Setting::Str("default".into())),
            Some(Setting::Int(20)),
            Some(Setting::Int(9)),
        ]
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn errors_explain_themselves() {
    let invalid = SMA.to_schema().check(&Settings::new()).unwrap_err();
    let error = PreferencesError::Invalid(invalid.clone());
    assert_eq!(error.to_string(), invalid.to_string());
    assert!(std::error::Error::source(&error).is_some());
}

/// The sorted file names currently in `folder`.
fn file_names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn toggle_theme_keys() -> KeyOverrides {
    let mut keys = KeyOverrides::new();
    keys.set(
        chord_from_text("control+t").unwrap(),
        Some(CommandRef {
            owner: Owner::App,
            command: "toggle-theme".into(),
        }),
    );
    keys
}

#[test]
fn hand_edits_survive_set_and_reset_app_values() {
    let folder = empty_folder("prefs-hand-edit-app-values");
    let path = folder.join("preferences.toml");
    let (app, pins, sma) = (APP.to_schema(), PINS.to_schema(), SMA.to_schema());
    let mut preferences = Preferences::open(&path).unwrap();
    preferences.set_app_value(&app, "mode", "dark").unwrap();

    fs::write(
        &path,
        "version = 1\n[app]\nmode = \"dark\"\ngrid = false\n\
         [keys]\n\"control+t\" = \"app/toggle-theme\"\n\
         [plugin.\"achart.sma\"]\nperiod = 42\n",
    )
    .unwrap();

    preferences
        .set_app_value(&pins, "picker.pinned", "src.kraken")
        .unwrap();
    let reopened = Preferences::open(&path).unwrap();
    assert_eq!(reopened, preferences, "memory matches the merged file");
    assert_eq!(
        preferences.app(&pins).str("picker.pinned"),
        Ok("src.kraken")
    );
    assert_eq!(preferences.app(&app).str("mode"), Ok("dark"));
    assert_eq!(preferences.app(&app).bool("grid"), Ok(false));
    assert_eq!(preferences.plugin("achart.sma", &sma).int("period"), Ok(42));
    assert_eq!(preferences.keys(), &toggle_theme_keys());

    fs::write(
        &path,
        "version = 1\n[app]\nmode = \"dark\"\ntheme = \"stone\"\ngrid = false\n\
         newer = 7\n\"picker.pinned\" = \"src.kraken\"\n\
         [keys]\n\"control+t\" = \"app/toggle-theme\"\n\
         [plugin.\"achart.sma\"]\nperiod = 42\n",
    )
    .unwrap();

    preferences.reset_app_values(&["mode", "theme"]).unwrap();
    assert_eq!(
        app_lines(&path),
        [
            "grid = false",
            "newer = 7",
            "\"picker.pinned\" = \"src.kraken\""
        ],
        "reset removes only its keys and keeps hand edits"
    );
    assert_eq!(preferences.app(&app).str("mode"), Ok("system"));
    assert_eq!(preferences.app(&app).bool("grid"), Ok(false));
    assert_eq!(preferences.plugin("achart.sma", &sma).int("period"), Ok(42));
    assert_eq!(preferences.keys(), &toggle_theme_keys());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn hand_edits_survive_set_app_set_plugin_and_set_keys() {
    let folder = empty_folder("prefs-hand-edit-sections");
    let path = folder.join("preferences.toml");
    let (app, pins, sma) = (APP.to_schema(), PINS.to_schema(), SMA.to_schema());
    let mut preferences = Preferences::open(&path).unwrap();
    preferences.set_app_value(&app, "mode", "dark").unwrap();

    fs::write(
        &path,
        "version = 1\n[app]\n\"picker.pinned\" = \"src.hand\"\n\
         [keys]\n\"control+t\" = \"app/toggle-theme\"\n\
         [plugin.\"achart.sma\"]\nperiod = 33\n",
    )
    .unwrap();
    preferences
        .set_app(&app, app.defaults().with("mode", "light"))
        .unwrap();
    assert_eq!(preferences.app(&app).str("mode"), Ok("light"));
    assert_eq!(preferences.app(&pins).str("picker.pinned"), Ok("src.hand"));
    assert_eq!(preferences.plugin("achart.sma", &sma).int("period"), Ok(33));
    assert_eq!(preferences.keys(), &toggle_theme_keys());

    fs::write(
        &path,
        "version = 1\n[app]\nmode = \"dark\"\n\
         [keys]\n\"control+t\" = \"app/toggle-theme\"\n\
         [plugin.\"other.sma\"]\nperiod = 99\n",
    )
    .unwrap();
    preferences
        .set_plugin("achart.sma", &sma, Settings::new().with("period", 15_i64))
        .unwrap();
    assert_eq!(preferences.app(&app).str("mode"), Ok("dark"));
    assert_eq!(preferences.plugin("achart.sma", &sma).int("period"), Ok(15));
    assert_eq!(preferences.plugin("other.sma", &sma).int("period"), Ok(99));
    assert_eq!(preferences.keys(), &toggle_theme_keys());

    fs::write(
        &path,
        "version = 1\n[app]\ngrid = false\n[plugin.\"achart.sma\"]\nperiod = 30\n",
    )
    .unwrap();
    preferences.set_keys(toggle_theme_keys()).unwrap();
    assert_eq!(preferences.app(&app).bool("grid"), Ok(false));
    assert_eq!(preferences.plugin("achart.sma", &sma).int("period"), Ok(30));
    assert_eq!(preferences.keys(), &toggle_theme_keys());
    assert_eq!(Preferences::open(&path).unwrap(), preferences);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn hand_created_file_after_open_on_empty_folder_is_kept() {
    let folder = empty_folder("prefs-hand-created");
    let path = folder.join("preferences.toml");
    let (app, pins, sma) = (APP.to_schema(), PINS.to_schema(), SMA.to_schema());
    let mut preferences = Preferences::open(&path).unwrap();
    assert!(!folder.exists(), "opening a missing file creates nothing");

    fs::create_dir_all(&folder).unwrap();
    fs::write(
        &path,
        "version = 1\n[app]\nmode = \"dark\"\n\
         [keys]\n\"control+t\" = \"app/toggle-theme\"\n\
         [plugin.\"achart.sma\"]\nperiod = 55\n",
    )
    .unwrap();

    preferences
        .set_app_value(&pins, "picker.pinned", "src.kraken")
        .unwrap();
    let reopened = Preferences::open(&path).unwrap();
    assert_eq!(reopened, preferences);
    assert_eq!(reopened.app(&app).str("mode"), Ok("dark"));
    assert_eq!(reopened.app(&pins).str("picker.pinned"), Ok("src.kraken"));
    assert_eq!(reopened.plugin("achart.sma", &sma).int("period"), Ok(55));
    assert_eq!(reopened.keys(), &toggle_theme_keys());
    fs::remove_dir_all(folder).unwrap();
}

fn assert_unchanged(
    preferences: &Preferences,
    snapshot: &Preferences,
    expected_disk: &str,
    label: &str,
) {
    assert_eq!(
        fs::read_to_string(preferences.path()).unwrap(),
        expected_disk,
        "{label}: disk untouched"
    );
    assert_eq!(preferences, snapshot, "{label}: memory untouched");
    assert_eq!(
        preferences.on_disk, snapshot.on_disk,
        "{label}: on_disk snapshot untouched"
    );
}

#[test]
fn hand_edit_to_damaged_version_or_oversized_file_is_refused_and_kept() {
    let folder = empty_folder("prefs-hand-damaged");
    let path = folder.join("preferences.toml");
    let (app, pins) = (APP.to_schema(), PINS.to_schema());
    let mut preferences = Preferences::open(&path).unwrap();
    preferences.set_app_value(&app, "mode", "dark").unwrap();
    let snapshot = preferences.clone();

    for (label, text, expected_line) in [
        ("typo line", "version = 1\n[app]\nmode = dark\n", "line 3"),
        ("missing version", "not valid toml\n", "line 1"),
    ] {
        fs::write(&path, text).unwrap();
        let error = preferences
            .set_app_value(&pins, "picker.pinned", "src.kraken")
            .unwrap_err();
        assert!(
            matches!(
                &error,
                PreferencesError::Io { error, .. } if error.kind() == io::ErrorKind::InvalidData
            ),
            "{label}: {error:?}"
        );
        assert!(
            error.to_string().contains(expected_line),
            "{label}: {error}"
        );
        assert_unchanged(&preferences, &snapshot, text, label);
    }

    let newer = "version = 3\n[app]\nmode = \"light\"\n";
    fs::write(&path, newer).unwrap();
    let error = preferences
        .set_app_value(&pins, "picker.pinned", "src.kraken")
        .unwrap_err();
    assert!(
        matches!(error, PreferencesError::Version { line: 1, .. }),
        "version error: {error:?}"
    );
    assert_unchanged(&preferences, &snapshot, newer, "newer version");

    let limit = usize::try_from(Preferences::MAX_BYTES).unwrap();
    let oversized = format!("version = 1\n{}", "#".repeat(limit));
    fs::write(&path, &oversized).unwrap();
    let error = preferences
        .set_app_value(&pins, "picker.pinned", "src.kraken")
        .unwrap_err();
    assert!(
        matches!(error, PreferencesError::TooLarge { .. }),
        "oversized error: {error:?}"
    );
    assert_unchanged(&preferences, &snapshot, &oversized, "oversized");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_oversized_first_save_leaves_the_folder_absent() {
    let folder = empty_folder("prefs-first-save-limit");
    let path = folder.join("preferences.toml");
    let mut preferences = Preferences::empty(&path);
    let limit = usize::try_from(Preferences::MAX_BYTES).unwrap();
    let error = preferences
        .set_app_value(&PINS.to_schema(), "picker.pinned", "x".repeat(limit))
        .unwrap_err();
    assert!(matches!(error, PreferencesError::TooLarge { .. }));
    assert_eq!(preferences, Preferences::empty(&path));
    assert!(!folder.exists());
}

#[test]
fn an_oversized_save_leaves_no_backup_and_a_retry_at_the_limit_succeeds() {
    let folder = empty_folder("prefs-save-limit");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    let original = "version = 1\n[app]\nmode = \"dark\"\n";
    fs::write(&path, original).unwrap();
    let mut preferences = Preferences::open(&path).unwrap();
    let snapshot = preferences.clone();
    let pins = PINS.to_schema();

    let limit = usize::try_from(Preferences::MAX_BYTES).unwrap();
    let overhead = file::write(&preferences.values).len() + "\"picker.pinned\" = \"\"\n".len();
    let value = "x".repeat(limit - overhead);
    let error = preferences
        .set_app_value(&pins, "picker.pinned", format!("{value}x"))
        .unwrap_err();
    assert!(matches!(error, PreferencesError::TooLarge { path: p } if p == path));
    assert_unchanged(&preferences, &snapshot, original, "oversized save");
    assert_eq!(file_names(&folder), ["preferences.toml"]);

    preferences
        .set_app_value(&pins, "picker.pinned", value.as_str())
        .unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), Preferences::MAX_BYTES);
    let reopened = Preferences::open(&path).unwrap();
    assert_eq!(reopened.app(&pins).str("picker.pinned"), Ok(value.as_str()));
    assert_eq!(
        fs::read_to_string(folder.join("preferences.v1.toml")).unwrap(),
        original
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn empty_handle_refuses_to_overwrite_unreadable_newer_file() {
    let folder = empty_folder("prefs-empty-newer");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    let newer = "version = 3\n[app]\nmode = \"light\"\n";
    fs::write(&path, newer).unwrap();
    let pins = PINS.to_schema();
    let mut from_empty = Preferences::empty(&path);
    assert!(matches!(
        from_empty.set_app_value(&pins, "picker.pinned", "src.kraken"),
        Err(PreferencesError::Version { line: 1, .. })
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), newer);
    assert_eq!(from_empty, Preferences::empty(&path));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn hand_editing_same_key_is_detected_for_same_length_and_noop_sync() {
    let folder = empty_folder("prefs-hand-same-key");
    let path = folder.join("preferences.toml");
    let (app, pins) = (APP.to_schema(), PINS.to_schema());
    let mut preferences = Preferences::open(&path).unwrap();
    preferences.set_app_value(&app, "mode", "dark").unwrap();
    preferences
        .set_app_value(&pins, "picker.pinned", "aa")
        .unwrap();

    // Same-length change to `picker.pinned`, plus changing `mode` away from the cached value.
    fs::write(
        &path,
        "version = 1\n[app]\ngrid = false\nmode = \"light\"\n\"picker.pinned\" = \"bb\"\n",
    )
    .unwrap();
    preferences.set_app_value(&app, "mode", "dark").unwrap();
    assert_eq!(preferences.app(&app).str("mode"), Ok("dark"));
    assert_eq!(preferences.app(&app).bool("grid"), Ok(false));
    assert_eq!(preferences.app(&pins).str("picker.pinned"), Ok("bb"));
    assert_eq!(Preferences::open(&path).unwrap(), preferences);

    // If a hand edit already set the requested value and fixed an earlier damaged line, a no-op
    // save refreshes memory without rewriting the file.
    let damaged = "version = 1\n[app]\ntheme = dark\nmode = \"light\"\n";
    fs::write(&path, damaged).unwrap();
    let mut preferences = Preferences::open(&path).unwrap();
    assert_eq!(preferences.damaged_lines().len(), 1);
    let cleaned = "# keep\nversion = 1\n[app]\ngrid = false\nmode = \"dark\"\n";
    fs::write(&path, cleaned).unwrap();
    preferences.set_app_value(&app, "mode", "dark").unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        cleaned,
        "matching hand edit avoids rewriting"
    );
    assert_eq!(preferences.app(&app).str("mode"), Ok("dark"));
    assert_eq!(preferences.app(&app).bool("grid"), Ok(false));
    assert_eq!(preferences.damaged_lines(), []);
    assert_eq!(preferences.on_disk.as_deref(), Some(cleaned.as_bytes()));
    assert_eq!(Preferences::open(&path).unwrap(), preferences);

    // Rewriting the old damaged bytes back must be caught on the next save, proving the no-op
    // sync updated the on-disk snapshot.
    fs::write(&path, damaged).unwrap();
    let error = preferences
        .set_app_value(&app, "mode", "light")
        .unwrap_err();
    assert!(
        matches!(
            &error,
            PreferencesError::Io { error, .. } if error.kind() == io::ErrorKind::InvalidData
        ),
        "reverting to old damaged bytes is detected and refused: {error:?}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn externally_removed_file_is_recreated_on_next_save() {
    let folder = empty_folder("prefs-removed");
    let path = folder.join("preferences.toml");
    let app = APP.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    preferences.set_app_value(&app, "mode", "dark").unwrap();
    preferences.set_app_value(&app, "grid", false).unwrap();

    fs::remove_file(&path).unwrap();
    preferences.reset_app_value("mode").unwrap();
    assert!(!path.exists(), "resetting after deletion writes nothing");
    assert_eq!(preferences.app(&app).str("mode"), Ok("system"));
    assert_eq!(preferences, Preferences::empty(&path));

    preferences.set_app_value(&app, "mode", "dark").unwrap();
    preferences.set_app_value(&app, "grid", false).unwrap();
    fs::remove_file(&path).unwrap();
    preferences.set_app_value(&app, "mode", "dark").unwrap();
    assert!(path.exists(), "saving after deletion recreates the file");
    assert_eq!(app_lines(&path), ["mode = \"dark\""]);
    assert_eq!(preferences.app(&app).bool("grid"), Ok(true));
    assert_eq!(Preferences::open(&path).unwrap(), preferences);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn partial_file_names_are_unique_and_skip_stale_files() {
    let folder = empty_folder("prefs-partials");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("preferences.toml");

    assert_eq!(
        partial_path(Path::new("dir/preferences.toml"), 123, 7),
        PathBuf::from("dir/preferences.toml.123.7.partial"),
        "partial name includes pid and sequence"
    );

    let (first, first_file) = create_partial(&path).unwrap();
    let (second, second_file) = create_partial(&path).unwrap();
    let pid_part = format!(".{}.", std::process::id());
    assert_ne!(first, second, "each write gets its own partial file");
    for partial in [&first, &second] {
        let name = partial.file_name().unwrap().to_str().unwrap();
        assert!(name.contains(&pid_part), "partial includes pid: {name}");
        assert!(name.ends_with(".partial"), "partial suffix: {name}");
    }
    drop((first_file, second_file));
    fs::remove_file(&first).unwrap();
    fs::remove_file(&second).unwrap();

    let occupied = partial_path(&path, 42, 0);
    fs::write(&occupied, "other").unwrap();
    let mut seq = 0_u64;
    let (picked, picked_file) = create_partial_with(&path, 42, || {
        let current = seq;
        seq += 1;
        current
    })
    .unwrap();
    assert_eq!(picked, partial_path(&path, 42, 1), "skips occupied partial");
    drop(picked_file);
    fs::remove_file(&picked).unwrap();
    assert_eq!(
        fs::read_to_string(&occupied).unwrap(),
        "other",
        "existing partial file is left untouched"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn create_partial_stops_at_attempt_limit_and_reports_missing_dir() {
    let folder = empty_folder("prefs-partial-errors");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("preferences.toml");
    let occupied = partial_path(&path, 42, 0);
    fs::write(&occupied, "other").unwrap();

    let mut attempts = 0_usize;
    let exhausted = create_partial_with(&path, 42, || {
        attempts += 1;
        0
    })
    .unwrap_err();
    assert_eq!(
        attempts, MAX_PARTIAL_ATTEMPTS,
        "stops after MAX_PARTIAL_ATTEMPTS without drawing an extra sequence"
    );
    assert!(
        matches!(
            &exhausted,
            PreferencesError::Io {
                path: error_path,
                error,
            } if error_path == &path && error.kind() == io::ErrorKind::AlreadyExists
        ),
        "exhausting attempts returns AlreadyExists for preferences path: {exhausted:?}"
    );
    assert_eq!(fs::read_to_string(&occupied).unwrap(), "other");

    let missing_dir = folder.join("missing").join("preferences.toml");
    let missing_err = create_partial_with(&missing_dir, 42, || 0).unwrap_err();
    assert!(
        matches!(
            &missing_err,
            PreferencesError::Io { error, .. } if error.kind() == io::ErrorKind::NotFound
        ),
        "missing folder fails immediately: {missing_err:?}"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn failed_rename_removes_its_partial_file() {
    let folder = empty_folder("prefs-partial-cleanup");
    let dir_target = folder.join("preferences.toml");
    fs::create_dir_all(&dir_target).unwrap();
    let error = replace_file(&dir_target, b"version = 1\n").unwrap_err();
    assert!(
        matches!(error, PreferencesError::Io { .. }),
        "rename over directory fails: {error:?}"
    );
    assert!(error.to_string().contains("preferences.toml"), "{error}");
    assert_eq!(
        file_names(&folder),
        ["preferences.toml"],
        "failed rename cleans up its partial file"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[cfg(windows)]
fn is_windows_sharing_error(error: &io::Error) -> bool {
    // Windows rejects renaming over an open file with ERROR_ACCESS_DENIED (5) or opening a
    // file mid-rename with ERROR_SHARING_VIOLATION (32).
    error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(32)
}

fn run_concurrent_writer(
    path: &Path,
    barrier: &std::sync::Barrier,
    tag: &str,
    steps: usize,
) -> usize {
    let schema = PINS.to_schema();
    let mut prefs = Preferences::open(path).unwrap();
    barrier.wait();
    let mut ok = 0_usize;
    for step in 0..steps {
        let value = format!("{tag}-{step}");
        match prefs.set_app_value(&schema, "picker.pinned", value) {
            Ok(()) => ok += 1,
            #[cfg(windows)]
            Err(PreferencesError::Io { error, .. }) if is_windows_sharing_error(&error) => {}
            Err(error) => panic!("{tag} step {step} failed: {error}"),
        }
    }
    ok
}

#[test]
fn concurrent_writers_never_mix_files_or_leave_partials() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Barrier};

    let folder = empty_folder("prefs-concurrent");
    let path = folder.join("preferences.toml");
    let pins = PINS.to_schema();
    let mut seed = Preferences::open(&path).unwrap();
    seed.set_app_value(&pins, "picker.pinned", "seed").unwrap();

    let barrier = Arc::new(Barrier::new(3));
    let done = Arc::new(AtomicBool::new(false));
    let first = {
        let (path, barrier) = (path.clone(), Arc::clone(&barrier));
        std::thread::spawn(move || run_concurrent_writer(&path, &barrier, "first", 40))
    };
    let second = {
        let (path, barrier) = (path.clone(), Arc::clone(&barrier));
        std::thread::spawn(move || run_concurrent_writer(&path, &barrier, "second", 40))
    };
    let reader = {
        let (path, barrier, done) = (path.clone(), Arc::clone(&barrier), Arc::clone(&done));
        std::thread::spawn(move || {
            barrier.wait();
            while !done.load(Ordering::Acquire) {
                match Preferences::open(&path) {
                    Ok(prefs) => {
                        assert_eq!(
                            prefs.damaged_lines(),
                            [],
                            "concurrent read saw damaged TOML"
                        );
                    }
                    #[cfg(windows)]
                    Err(PreferencesError::Io { error, .. }) if is_windows_sharing_error(&error) => {
                    }
                    Err(error) => panic!("concurrent read failed: {error}"),
                }
            }
        })
    };

    let (first_ok, second_ok) = (first.join().unwrap(), second.join().unwrap());
    done.store(true, Ordering::Release);
    reader.join().unwrap();

    #[cfg(not(windows))]
    assert_eq!((first_ok, second_ok), (40, 40), "every unix save succeeds");
    #[cfg(windows)]
    assert!(first_ok > 0 && second_ok > 0, "both writers made progress");

    let final_prefs = Preferences::open(&path).unwrap();
    assert_eq!(final_prefs.damaged_lines(), [], "final file is clean TOML");
    assert_eq!(
        file_names(&folder),
        ["preferences.toml"],
        "no partial files remain after concurrent writes"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn debug_output_is_deterministic_across_writes() {
    let empty_debug = format!("{:?}", Preferences::empty("preferences.toml"));
    assert!(
        !empty_debug.contains(".partial"),
        "debug omits partial names: {empty_debug}"
    );
    assert!(
        !empty_debug.contains(&std::process::id().to_string()),
        "debug omits process id: {empty_debug}"
    );

    let folder = empty_folder("prefs-debug");
    let path = folder.join("preferences.toml");
    let app = APP.to_schema();
    let mut first = Preferences::open(&path).unwrap();
    first.set_app_value(&app, "mode", "dark").unwrap();
    let first_debug = format!("{first:?}");

    fs::remove_file(&path).unwrap();
    let mut second = Preferences::open(&path).unwrap();
    second.set_app_value(&app, "mode", "dark").unwrap();
    assert_eq!(
        format!("{second:?}"),
        first_debug,
        "debug output doesn't depend on the partial counter"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn equality_and_debug_ignore_raw_disk_bytes() {
    let folder = empty_folder("prefs-eq-debug");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("preferences.toml");
    let app = APP.to_schema();

    let mut round_tripped = Preferences::open(&path).unwrap();
    round_tripped.set_app_value(&app, "mode", "dark").unwrap();
    round_tripped.reset_app_value("mode").unwrap();
    assert!(round_tripped.on_disk.is_some());
    assert_eq!(
        round_tripped,
        Preferences::empty(&path),
        "resetting to empty matches Preferences::empty despite cached file bytes"
    );

    fs::write(&path, "version = 1\n[app]\nmode = \"dark\"\n").unwrap();
    let lf = Preferences::open(&path).unwrap();
    fs::write(
        &path,
        "# comment\r\nversion = 1\r\n[app]\r\nmode = \"dark\"\r\n",
    )
    .unwrap();
    let crlf = Preferences::open(&path).unwrap();
    assert_ne!(lf.on_disk, crlf.on_disk);
    assert_eq!(lf, crlf, "LF and CRLF/commented files open equal");

    let debug = format!("{lf:?}");
    assert_eq!(debug, format!("{crlf:?}"));
    assert!(debug.starts_with("Preferences {"), "{debug}");
    assert!(debug.contains("path:"), "{debug}");
    assert!(debug.contains("values:"), "{debug}");
    assert!(debug.contains("damaged:"), "{debug}");
    assert!(!debug.contains("on_disk"), "debug omits raw bytes: {debug}");

    // Each compared field affects PartialEq independently.
    assert_ne!(
        Preferences::empty(&path),
        Preferences::empty(folder.join("other.toml")),
        "different path"
    );
    assert_ne!(lf, Preferences::empty(&path), "different values");
    fs::write(&path, "version = 1\n[app]\ntheme = dark\n").unwrap();
    let damaged = Preferences::open(&path).unwrap();
    assert_eq!(damaged.values, Values::default());
    assert_ne!(
        damaged,
        Preferences::empty(&path),
        "different damaged lines"
    );
    fs::remove_dir_all(folder).unwrap();
}

/// [`SMA`] after a step that renames `period` to `length`.
const SMA_2: StaticSettingsSchema = StaticSettingsSchema::new(&[StaticGroup::inputs(
    "Inputs",
    &[StaticField::int("length", "Length", 20, 1..=500, 1)],
)])
.with_version(2)
.with_steps(&[
    achart_abi::settings_schema::StaticStep::to(2).with_renames(&[
        achart_abi::settings_schema::StaticRename::new("period", "length"),
    ]),
]);

const VERSION_1: &str = "version = 1\n[app]\nmode = \"dark\"\n\
     [plugin.\"achart.sma\"]\nperiod = 20\n[plugin.\"other.sma\"]\nperiod = 9\n";

#[test]
fn a_version_1_section_reads_as_your_defaults_without_the_plugins_defaults() {
    let folder = empty_folder("prefs-v1-read");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, VERSION_1).unwrap();
    let sma = SMA.to_schema();
    let preferences = Preferences::open(&path).unwrap();
    assert_eq!(
        preferences.your_defaults("achart.sma", &sma),
        SavedDefaults {
            version: 1,
            ..SavedDefaults::default()
        }
    );
    assert_eq!(
        preferences.your_defaults("other.sma", &sma),
        SavedDefaults {
            version: 1,
            values: Settings::new().with("period", 9_i64),
            variants: Vec::new(),
        }
    );
    assert_eq!(preferences.plugin("other.sma", &sma).int("period"), Ok(9));
    assert_eq!(
        preferences.your_defaults("missing", &SMA_2.to_schema()),
        SavedDefaults {
            version: 2,
            ..SavedDefaults::default()
        },
        "a plugin with no section has none, for its own version"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), VERSION_1);
    assert_eq!(
        file_names(&folder),
        ["preferences.toml"],
        "reading writes nothing"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn the_first_save_over_version_1_keeps_it_beside_and_writes_version_2() {
    let folder = empty_folder("prefs-v1-backup");
    let path = folder.join("preferences.toml");
    let backup = folder.join("preferences.v1.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, VERSION_1).unwrap();
    let (app, sma) = (APP.to_schema(), SMA.to_schema());
    let mut preferences = Preferences::open(&path).unwrap();
    preferences.set_app_value(&app, "grid", false).unwrap();
    assert_eq!(fs::read_to_string(&backup).unwrap(), VERSION_1);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "version = 2\n\n[app]\ngrid = false\nmode = \"dark\"\n\n[keys]\n\n\
         [settings-versions]\n\n[plugin.\"achart.sma\"]\nperiod = 20\n\n\
         [plugin.\"other.sma\"]\nperiod = 9\n",
        "a section nothing edited keeps reading as version 1's"
    );
    let reopened = Preferences::open(&path).unwrap();
    assert_eq!(
        reopened.your_defaults("achart.sma", &sma),
        preferences.your_defaults("achart.sma", &sma)
    );

    fs::remove_file(&backup).unwrap();
    preferences.set_app_value(&app, "grid", true).unwrap();
    assert!(!backup.exists(), "a save over version 2 keeps no copy");

    fs::write(&backup, "the first copy\n").unwrap();
    fs::write(&path, VERSION_1).unwrap();
    preferences.set_app_value(&app, "grid", false).unwrap();
    assert_eq!(
        fs::read_to_string(&backup).unwrap(),
        "the first copy\n",
        "a copy that's there stays"
    );
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .starts_with("version = 2\n")
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_version_1_file_written_since_opening_is_kept_too() {
    let folder = empty_folder("prefs-v1-changed");
    let path = folder.join("prefs");
    let mut preferences = Preferences::open(&path).unwrap();
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, VERSION_1).unwrap();
    preferences.set_keys(KeyOverrides::new()).unwrap();
    assert_eq!(
        fs::read_to_string(folder.join("prefs.v1")).unwrap(),
        VERSION_1
    );
    assert_eq!(preferences.app(&APP.to_schema()).str("mode"), Ok("dark"));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_edit_of_a_version_1_section_drops_its_defaults_and_records_the_version() {
    let folder = empty_folder("prefs-v1-edit");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        &path,
        "version = 1\n[plugin.\"achart.sma\"]\nperiod = 20\nold = 1\n",
    )
    .unwrap();
    let sma = SMA.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    let changes = preferences
        .set_plugin_fields(
            "achart.sma",
            None,
            &sma,
            &[("period", Some(Setting::Int(30)))],
        )
        .unwrap();
    assert_eq!(
        changes,
        [FieldChange {
            plugin: "achart.sma".into(),
            variant: None,
            field: "period".into(),
            before: None,
            after: Some(Setting::Int(30)),
        }],
        "the default the version 1 section held isn't a value the user set"
    );
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.ends_with(
            "[settings-versions]\n\"achart.sma\" = 1\n\n\
             [plugin.\"achart.sma\"]\nold = 1\nperiod = 30\n"
        ),
        "a setting the schema doesn't have stays, as in any layer: {text}"
    );
    fs::remove_dir_all(folder).unwrap();
}

const VARIANTS: &str = "version = 2\n\n[app]\n\n[keys]\n\n\
     [settings-versions]\n\"achart.sma\" = 1\n\n\
     [plugin.\"achart.sma\"]\nperiod = 30\n\n\
     [plugin.\"achart.sma\".timeframe.\"1h\"]\nperiod = 50\n\n\
     [plugin.\"achart.sma\".symbol.\"BTC/USD\"]\nperiod = 7\n\n\
     [plugin.\"achart.sma\".symbol.\"BTC/USD\".timeframe.\"1h\"]\nperiod = 9\n";

#[test]
fn variants_read_in_the_stacks_order_and_write_back_as_they_were() {
    let folder = empty_folder("prefs-variants");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, VARIANTS).unwrap();
    let sma = SMA.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    let period = |value: i64| Settings::new().with("period", value);
    let saved = SavedDefaults {
        version: 1,
        values: period(30),
        variants: vec![
            (Variant::Timeframe("1h".into()), period(50)),
            (Variant::Symbol("BTC/USD".into()), period(7)),
            (
                Variant::Both {
                    symbol: "BTC/USD".into(),
                    timeframe: "1h".into(),
                },
                period(9),
            ),
        ],
    };
    assert_eq!(preferences.your_defaults("achart.sma", &sma), saved);
    let yours = saved.as_your_defaults();
    assert_eq!(
        (yours.version, yours.values, yours.variants),
        (1, &saved.values, saved.variants.as_slice())
    );
    assert_eq!(preferences.plugin("achart.sma", &sma), period(30));

    preferences
        .set_app_value(&APP.to_schema(), "grid", false)
        .unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(text, VARIANTS.replace("[app]\n", "[app]\ngrid = false\n"));
    assert_eq!(file_names(&folder), ["preferences.toml"]);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_edit_of_an_older_section_migrates_it_with_its_variants() {
    let folder = empty_folder("prefs-migrate");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, VARIANTS).unwrap();
    let sma = SMA_2.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    assert_eq!(preferences.plugin("achart.sma", &sma).int("length"), Ok(30));
    assert_eq!(
        preferences.your_defaults("achart.sma", &sma).version,
        1,
        "a copy keeps the version, so the resolver migrates it"
    );
    preferences
        .set_plugin_fields(
            "achart.sma",
            None,
            &sma,
            &[("length", Some(Setting::Int(40)))],
        )
        .unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.ends_with(
            "[settings-versions]\n\"achart.sma\" = 2\n\n\
             [plugin.\"achart.sma\"]\nlength = 40\n\n\
             [plugin.\"achart.sma\".timeframe.\"1h\"]\nlength = 50\n\n\
             [plugin.\"achart.sma\".symbol.\"BTC/USD\"]\nlength = 7\n\n\
             [plugin.\"achart.sma\".symbol.\"BTC/USD\".timeframe.\"1h\"]\nlength = 9\n"
        ),
        "{text}"
    );
    assert!(preferences.migration_backups().is_empty());
    assert!(!folder.join("preferences.achart.sma-v1.toml").exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn losing_a_variant_keeps_the_file_as_reread_only_on_the_first_save() {
    let folder = empty_folder("prefs-lost-variant");
    let path = folder.join("my.prefs.toml");
    let backup = folder.join("my.prefs.achart.sma-v1.toml");
    let sma = SMA_2.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let original = VARIANTS.replace("period = 50", "period = 501");
    fs::write(&path, &original).unwrap();
    preferences
        .set_plugin_fields(
            "achart.sma",
            None,
            &sma,
            &[("length", Some(Setting::Int(30)))],
        )
        .unwrap();
    assert!(!backup.exists());
    assert!(preferences.migration_backups().is_empty());

    let edited = original.replace("period = 7", "period = 8");
    fs::write(&path, &edited).unwrap();
    preferences
        .set_plugin_fields(
            "achart.sma",
            None,
            &sma,
            &[("length", Some(Setting::Int(40)))],
        )
        .unwrap();
    assert_eq!(
        preferences.migration_backups(),
        std::slice::from_ref(&backup)
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), edited);
    assert!(!fs::read_to_string(&path).unwrap().contains("501"));
    preferences
        .set_plugin("achart.sma", &sma, sma.defaults())
        .unwrap();
    assert!(preferences.migration_backups().is_empty());
    assert_eq!(fs::read_to_string(&backup).unwrap(), edited);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_matching_backup_cannot_hide_a_create_error_other_than_a_collision() {
    let folder = empty_folder("prefs-backup-create-error");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("prefs.achart.sma-v1");
    fs::write(&path, VARIANTS).unwrap();
    let denied = io::ErrorKind::PermissionDenied;
    let error = reuse_backup(&path, VARIANTS.as_bytes(), denied.into()).unwrap_err();
    assert_eq!(error.kind(), denied);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_different_backup_blocks_the_save_but_an_identical_copy_allows_a_retry() {
    let folder = empty_folder("prefs-backup-conflict");
    let path = folder.join("prefs");
    let backup = folder.join("prefs.achart.sma-v1");
    fs::create_dir_all(&folder).unwrap();
    let original = VARIANTS.replace("period = 30", "obsolete = 30");
    fs::write(&path, &original).unwrap();
    fs::write(&backup, "earlier copy").unwrap();
    let sma = SMA_2.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    assert!(matches!(
        preferences.set_plugin("achart.sma", &sma, sma.defaults()),
        Err(PreferencesError::Io { path, .. }) if path == backup
    ));
    assert_eq!(fs::read_to_string(&backup).unwrap(), "earlier copy");
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert_eq!(preferences.your_defaults("achart.sma", &sma).version, 1);
    assert!(preferences.migration_backups().is_empty());
    fs::write(&backup, &original).unwrap();
    preferences
        .set_plugin("achart.sma", &sma, sma.defaults())
        .unwrap();
    assert_eq!(preferences.migration_backups(), &[backup]);
    assert_eq!(preferences.your_defaults("achart.sma", &sma).version, 2);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn removing_rules_keeps_a_copy_for_each_migrated_plugin_that_lost_values() {
    let folder = empty_folder("prefs-rule-backups");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    let mut original = VARIANTS.replace("period = 30", "obsolete = 30").replace(
        "\"achart.sma\" = 1",
        "\"achart.sma\" = 1\n\"other.sma\" = 1",
    );
    original.push_str("\n[plugin.\"other.sma\".timeframe.\"1h\"]\nperiod = 5\nold = 2\n");
    fs::write(&path, &original).unwrap();
    let mut preferences = Preferences::open(&path).unwrap();
    let sma = SMA_2.to_schema();
    preferences.remove_rules(|_| true, |_| Some(&sma)).unwrap();
    let backups = [
        folder.join("preferences.achart.sma-v1.toml"),
        folder.join("preferences.other.sma-v1.toml"),
    ];
    assert_eq!(preferences.migration_backups(), backups);
    for backup in backups {
        assert_eq!(fs::read_to_string(backup).unwrap(), original);
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn undo_keeps_both_the_old_layout_and_the_dropped_plugin_values() {
    let folder = empty_folder("prefs-undo-backups");
    let path = folder.join("preferences.toml");
    let backup = folder.join("preferences.achart.sma-v1.toml");
    fs::create_dir_all(&folder).unwrap();
    let original = "version = 1\n[plugin.\"achart.sma\"]\nperiod = 30\nold = 2\n";
    fs::write(&path, original).unwrap();
    let mut preferences = Preferences::open(&path).unwrap();
    let sma = SMA_2.to_schema();
    let undo = FieldChange {
        plugin: "achart.sma".into(),
        variant: None,
        field: "length".into(),
        before: Some(Setting::Int(30)),
        after: None,
    };
    preferences.make_changes(&[undo], |_| Some(&sma)).unwrap();
    assert_eq!(
        fs::read_to_string(folder.join("preferences.v1.toml")).unwrap(),
        original
    );
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    assert_eq!(preferences.migration_backups(), &[backup]);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_section_for_a_newer_settings_version_is_kept_and_not_applied() {
    let folder = empty_folder("prefs-newer-section");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    let newer = VARIANTS.replace("\"achart.sma\" = 1", "\"achart.sma\" = 3");
    fs::write(&path, &newer).unwrap();
    let sma = SMA.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    assert_eq!(preferences.plugin("achart.sma", &sma), sma.defaults());
    assert_eq!(preferences.your_defaults("achart.sma", &sma).version, 3);

    let error = preferences
        .set_plugin_fields(
            "achart.sma",
            None,
            &sma,
            &[("period", Some(Setting::Int(40)))],
        )
        .unwrap_err();
    assert!(
        matches!(&error, PreferencesError::NewerSettings { plugin, version: 3 } if plugin == "achart.sma"),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "your defaults for `achart.sma` are for its settings version 3, newer than the installed \
         plugin's"
    );
    assert!(matches!(
        preferences.set_plugin("achart.sma", &sma, sma.defaults()),
        Err(PreferencesError::NewerSettings { .. })
    ));
    let undo = FieldChange {
        plugin: "achart.sma".into(),
        variant: None,
        field: "period".into(),
        before: Some(Setting::Int(30)),
        after: None,
    };
    preferences.make_changes(&[undo], |_| Some(&sma)).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), newer);

    preferences
        .set_app_value(&APP.to_schema(), "grid", false)
        .unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(text, newer.replace("[app]\n", "[app]\ngrid = false\n"));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_undo_skips_a_plugin_with_no_schema() {
    let folder = empty_folder("prefs-undo-unloaded");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, VARIANTS).unwrap();
    let mut preferences = Preferences::open(&path).unwrap();
    let undo = FieldChange {
        plugin: "achart.sma".into(),
        variant: None,
        field: "period".into(),
        before: Some(Setting::Int(30)),
        after: None,
    };
    preferences
        .make_changes(std::slice::from_ref(&undo), |_| None)
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), VARIANTS);
    let sma = SMA.to_schema();
    preferences.make_changes(&[undo], |_| Some(&sma)).unwrap();
    assert!(
        !fs::read_to_string(&path)
            .unwrap()
            .contains("[plugin.\"achart.sma\"]\nperiod = 30\n")
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_refused_edit_still_reads_the_file_that_changed_on_disk() {
    let folder = empty_folder("prefs-refused-reads");
    let path = folder.join("preferences.toml");
    let sma = SMA.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    fs::create_dir_all(&folder).unwrap();
    let newer = VARIANTS.replace("\"achart.sma\" = 1", "\"achart.sma\" = 3");
    fs::write(&path, &newer).unwrap();
    assert!(matches!(
        preferences.set_plugin_fields(
            "achart.sma",
            None,
            &sma,
            &[("period", Some(Setting::Int(5)))]
        ),
        Err(PreferencesError::NewerSettings { .. })
    ));
    assert_eq!(preferences.your_defaults("achart.sma", &sma).version, 3);
    assert_eq!(fs::read_to_string(&path).unwrap(), newer);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_edit_that_changes_nothing_keeps_what_the_file_holds() {
    let folder = empty_folder("prefs-no-change");
    let path = folder.join("preferences.toml");
    let sma = SMA.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, "version = 1\n[plugin.\"achart.sma\"]\nperiod = 20\n").unwrap();
    preferences
        .set_plugin_fields("achart.sma", None, &sma, &[("other", None)])
        .unwrap();
    assert_eq!(
        preferences,
        Preferences::open(&path).unwrap(),
        "the migration that found nothing to change isn't kept"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_step_over_a_version_1_section_that_holds_another_value_is_left_alone() {
    let folder = empty_folder("prefs-v1-other");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, "version = 1\n[plugin.\"achart.sma\"]\nperiod = 25\n").unwrap();
    let sma = SMA.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    let stale = FieldChange {
        plugin: "achart.sma".into(),
        variant: None,
        field: "period".into(),
        before: Some(Setting::Int(20)),
        after: Some(Setting::Int(40)),
    };
    preferences.make_changes(&[stale], |_| Some(&sma)).unwrap();
    assert_eq!(preferences.plugin("achart.sma", &sma).int("period"), Ok(25));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_step_recorded_over_a_version_1_default_still_walks() {
    let folder = empty_folder("prefs-v1-walk");
    let path = folder.join("preferences.toml");
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, "version = 1\n[plugin.\"achart.sma\"]\nperiod = 20\n").unwrap();
    let sma = SMA.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    let redo = FieldChange {
        plugin: "achart.sma".into(),
        variant: None,
        field: "period".into(),
        before: Some(Setting::Int(20)),
        after: Some(Setting::Int(30)),
    };
    preferences.make_changes(&[redo], |_| Some(&sma)).unwrap();
    assert_eq!(preferences.plugin("achart.sma", &sma).int("period"), Ok(30));

    let stale = FieldChange {
        plugin: "achart.sma".into(),
        variant: None,
        field: "period".into(),
        before: Some(Setting::Int(20)),
        after: Some(Setting::Int(40)),
    };
    preferences.make_changes(&[stale], |_| Some(&sma)).unwrap();
    assert_eq!(
        preferences.plugin("achart.sma", &sma).int("period"),
        Ok(30),
        "once the section is version 2, a field holding another value is left alone"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn removing_rules_a_file_doesnt_hold_writes_nothing() {
    let folder = empty_folder("prefs-remove-no-rules");
    let path = folder.join("preferences.toml");
    let sma = SMA.to_schema();
    let mut empty = Preferences::open(&path).unwrap();
    assert!(!empty.has_rules(|_| true));
    assert_eq!(empty.remove_rules(|_| true, |_| Some(&sma)).unwrap(), []);
    assert!(!path.exists(), "removing nothing writes nothing");
}

/// [`VARIANTS`] without the values for every symbol and timeframe, with a 1h rule of three more
/// plugins: `b.sma`, `gone.sma`, which a test has no schema for, and `newer.sma`, for a newer
/// settings version.
fn rules_file() -> String {
    format!(
        "{}\n[plugin.\"b.sma\".timeframe.\"1h\"]\nperiod = 7\nother = 1\n\
         [plugin.\"gone.sma\".timeframe.\"1h\"]\nperiod = 3\n\
         [plugin.\"newer.sma\".timeframe.\"1h\"]\nperiod = 4\n",
        VARIANTS
            .replace("[plugin.\"achart.sma\"]\nperiod = 30\n", "")
            .replace(
                "[settings-versions]\n",
                "[settings-versions]\n\"newer.sma\" = 9\n"
            )
    )
}

#[test]
fn removing_rules_writes_once_and_only_the_rules_picked() {
    let folder = empty_folder("prefs-remove-rules");
    let path = folder.join("preferences.toml");
    let hour = DefaultsVariant::Timeframe("1h".into());
    let picks_hour = |variant: &DefaultsVariant| *variant == hour;
    let sma = SMA.to_schema();
    let loaded = |plugin: &str| (plugin != "gone.sma").then_some(&sma);
    fs::create_dir_all(&folder).unwrap();
    fs::write(&path, rules_file()).unwrap();
    let mut preferences = Preferences::open(&path).unwrap();
    assert!(preferences.has_rules(picks_hour));
    let changes = preferences.remove_rules(picks_hour, loaded).unwrap();
    assert!(
        changes
            .iter()
            .all(|change| change.variant.as_ref() == Some(&hour) && change.after.is_none())
    );
    let removed: Vec<_> = changes
        .iter()
        .map(|change| {
            (
                change.plugin.as_str(),
                change.field.as_str(),
                &change.before,
            )
        })
        .collect();
    let before = |value: i64| Some(Setting::Int(value));
    assert_eq!(
        removed,
        [
            ("achart.sma", "period", &before(50)),
            ("b.sma", "other", &before(1)),
            ("b.sma", "period", &before(7)),
        ],
        "each removed field with its value before"
    );
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        !text.contains("b.sma"),
        "a section left empty is dropped: {text}"
    );
    assert!(
        !text.contains("[plugin.\"achart.sma\".timeframe.\"1h\"]")
            && text.contains("[plugin.\"achart.sma\".symbol.\"BTC/USD\".timeframe.\"1h\"]"),
        "only the rules picked go: {text}"
    );
    assert!(
        text.contains("[plugin.\"gone.sma\".timeframe.\"1h\"]")
            && text.contains("[plugin.\"newer.sma\".timeframe.\"1h\"]"),
        "the rules of a plugin with no schema or of a newer settings version stay: {text}"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_rule_names_its_rule_only_with_every_part_it_has_filled_in() {
    let timeframe = |text: &str| DefaultsVariant::Timeframe(text.into());
    let symbol = |text: &str| DefaultsVariant::Symbol(text.into());
    let both = |symbol: &str, timeframe: &str| DefaultsVariant::Both {
        symbol: symbol.into(),
        timeframe: timeframe.into(),
    };
    assert!(names_its_rule(None), "every symbol and timeframe");
    assert!(names_its_rule(Some(&timeframe("1h"))));
    assert!(!names_its_rule(Some(&timeframe(""))));
    assert!(names_its_rule(Some(&symbol("BTCUSDT"))));
    assert!(!names_its_rule(Some(&symbol(""))));
    assert!(names_its_rule(Some(&both("BTCUSDT", "1h"))));
    assert!(!names_its_rule(Some(&both("", "1h"))), "an empty symbol");
    assert!(
        !names_its_rule(Some(&both("BTCUSDT", ""))),
        "an empty timeframe"
    );
    assert!(!names_its_rule(Some(&both("", ""))));
}
