use achart_abi::settings_schema::ToSchema;
use std::fs;

use achart_abi::{Setting, Settings};
use achart_host::settings_schema::{StaticField, StaticGroup, StaticSettingsSchema};

use super::*;
use crate::keymap::{CommandRef, chord_from_text};
use crate::tests::empty_folder;

const APP: StaticSettingsSchema = StaticSettingsSchema {
    groups: &[
        crate::APPEARANCE,
        StaticGroup {
            label: "Chart",
            fields: &[StaticField::bool("grid", "Grid", true)],
        },
    ],
};

const SMA: StaticSettingsSchema = StaticSettingsSchema {
    groups: &[StaticGroup {
        label: "Inputs",
        fields: &[StaticField::int("period", "Period", 20, 1..=500, 1)],
    }],
};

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
    assert!(!folder.join("nested/preferences.toml.partial").exists());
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
const PINS: StaticSettingsSchema = StaticSettingsSchema {
    groups: &[StaticGroup {
        label: "Picker",
        fields: &[StaticField::text("picker.pinned", "Pinned", "")],
    }],
};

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
    let pins = PINS.to_schema();
    let mut preferences = Preferences::open(&path).unwrap();
    preferences
        .set_app_value(&pins, "picker.pinned", "src.kraken")
        .unwrap();
    fs::remove_file(&path).unwrap();
    preferences.reset_app_value("mode").unwrap();
    assert!(!path.exists(), "a reset of what isn't saved writes nothing");
    preferences
        .set_app_value(&pins, "picker.pinned", "src.kraken")
        .unwrap();
    assert!(!path.exists(), "a set of the value saved writes nothing");
    preferences
        .set_app_value(&pins, "picker.pinned", "src.sample")
        .unwrap();
    assert!(path.exists(), "a set of another value writes");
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
    fs::write(&path, "version = 2\n").unwrap();
    let error = Preferences::open(&path).unwrap_err();
    assert!(
        matches!(error, PreferencesError::Version { line: 1, .. }),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "{} line 1: expected `version = 1`, so another version of the app wrote it",
            path.display()
        )
    );
    assert!(std::error::Error::source(&error).is_none());
    assert_eq!(fs::read_to_string(&path).unwrap(), "version = 2\n");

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
