use std::fs;
use std::path::Path;

use achart_abi::settings_schema::ToSchema;
use achart_abi::settings_schema::check_static;
use achart_host::settings_schema::{FieldKind, StaticField, StaticGroup, StaticSettingsSchema};

use super::*;
use crate::tests::empty_folder;

fn appearance(theme: &str, overlays: &[&str], mode: ModeSetting) -> Appearance {
    Appearance {
        theme: theme.to_owned(),
        overlays: overlays.iter().map(|&name| name.to_owned()).collect(),
        mode,
    }
}

#[test]
fn appearance_has_a_theme_overlays_and_a_mode() {
    let schema = StaticSettingsSchema {
        groups: &[APPEARANCE],
    };
    assert_eq!(check_static(&schema), Ok(()));
    let schema = schema.to_schema();
    let kind = |name| schema.field(name).map(|field| field.kind.clone());
    assert_eq!(
        kind(THEME_SETTING),
        Some(FieldKind::Text {
            default: "default".to_owned()
        })
    );
    assert_eq!(
        kind(OVERLAYS_SETTING),
        Some(FieldKind::Text {
            default: String::new()
        })
    );
    let Some(FieldKind::Choice { default, options }) = kind(MODE_SETTING) else {
        panic!("the mode is a choice");
    };
    assert_eq!(default, "system");
    let values: Vec<_> = options.iter().map(|option| option.value.as_str()).collect();
    assert_eq!(values, ["system", "light", "dark"]);
    assert_eq!(
        Appearance::from_settings(&schema.defaults()),
        Appearance::default(),
        "the defaults"
    );
    assert_eq!(
        Appearance::default(),
        appearance("default", &[], ModeSetting::System)
    );
}

#[test]
fn appearance_reads_and_writes_the_settings() {
    let picked = appearance("stone", &["red-up", "projector"], ModeSetting::Dark);
    let settings = picked.write(Settings::new().with("grid", true));
    assert_eq!(
        settings,
        Settings::new()
            .with("grid", true)
            .with(THEME_SETTING, "stone")
            .with(OVERLAYS_SETTING, "red-up projector")
            .with(MODE_SETTING, "dark"),
        "written"
    );
    assert_eq!(Appearance::from_settings(&settings), picked, "read back");
    let spaced = Settings::new().with(OVERLAYS_SETTING, "  red-up \t projector ");
    assert_eq!(
        Appearance::from_settings(&spaced).overlays,
        ["red-up", "projector"],
        "any spaces"
    );
    let unknown = Settings::new().with(MODE_SETTING, "sepia");
    assert_eq!(
        Appearance::from_settings(&unknown).mode,
        ModeSetting::System,
        "an unknown mode"
    );
}

#[test]
fn the_old_themes_read_as_the_default_in_their_mode() {
    let old = |name: &str| Appearance::from_settings(&Settings::new().with(THEME_SETTING, name));
    assert_eq!(old("light"), appearance("default", &[], ModeSetting::Light));
    assert_eq!(old("dark"), appearance("default", &[], ModeSetting::Dark));
    assert_eq!(
        old("color-blind"),
        appearance("default", &["color-blind"], ModeSetting::Light)
    );
    assert_eq!(
        old("default"),
        appearance("default", &[], ModeSetting::System),
        "the new name"
    );
    let with_overlays = Settings::new()
        .with(THEME_SETTING, "color-blind")
        .with(OVERLAYS_SETTING, "red-up");
    assert_eq!(
        Appearance::from_settings(&with_overlays).overlays,
        ["color-blind", "red-up"],
        "the overlay goes under the others"
    );
    let already = Settings::new()
        .with(THEME_SETTING, "color-blind")
        .with(OVERLAYS_SETTING, "red-up color-blind");
    assert_eq!(
        Appearance::from_settings(&already).overlays,
        ["red-up", "color-blind"],
        "once"
    );
}

#[test]
fn a_mode_the_user_picked_wins_over_the_old_themes() {
    let old = |name: &str, mode: &str| {
        Appearance::from_settings(
            &Settings::new()
                .with(THEME_SETTING, name)
                .with(MODE_SETTING, mode),
        )
    };
    assert_eq!(
        old("dark", "light"),
        appearance("default", &[], ModeSetting::Light)
    );
    assert_eq!(
        old("light", "dark"),
        appearance("default", &[], ModeSetting::Dark)
    );
    assert_eq!(
        old("color-blind", "dark"),
        appearance("default", &["color-blind"], ModeSetting::Dark)
    );
    assert_eq!(
        old("dark", "system"),
        appearance("default", &[], ModeSetting::Dark),
        "system is the default, which a file from before ADR 0060 reads as"
    );
}

#[test]
fn writing_the_appearance_replaces_the_old_theme() {
    let saved = Settings::new()
        .with(THEME_SETTING, "dark")
        .with(MODE_SETTING, "system");
    let read = Appearance::from_settings(&saved);
    let written = read.write(saved);
    assert_eq!(written.str(THEME_SETTING), Ok("default"));
    assert_eq!(written.str(MODE_SETTING), Ok("dark"));
    let mut light = Appearance::from_settings(&written);
    assert_eq!(light, read, "read back as written");
    light.mode = ModeSetting::Light;
    let switched = light.write(written);
    assert_eq!(
        Appearance::from_settings(&switched).mode,
        ModeSetting::Light,
        "the old theme no longer decides the mode"
    );
}

#[test]
fn the_mode_setting_picks_the_mode() {
    for system in Mode::ALL {
        assert_eq!(ModeSetting::Light.mode(system), Mode::Light);
        assert_eq!(ModeSetting::Dark.mode(system), Mode::Dark);
        assert_eq!(ModeSetting::System.mode(system), system);
    }
    for mode in ModeSetting::ALL {
        assert_eq!(ModeSetting::from_name(mode.name()), Some(mode));
    }
    assert_eq!(ModeSetting::from_name("Light"), None);
}

#[test]
fn appearance_fields_let_an_app_name_its_default_theme() {
    const CUSTOM_FIELDS: [StaticField; 3] = appearance_fields("achart");
    const CUSTOM_GROUP: StaticGroup = StaticGroup {
        label: "Appearance",
        fields: &CUSTOM_FIELDS,
    };
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema {
        groups: &[CUSTOM_GROUP],
    };
    assert_eq!(check_static(&SCHEMA), Ok(()), "custom schema is valid");
    let schema = SCHEMA.to_schema();
    assert_eq!(
        schema.field(THEME_SETTING).map(|field| field.kind.clone()),
        Some(FieldKind::Text {
            default: "achart".to_owned(),
        }),
        "theme field defaults to the app's bundled theme"
    );
    assert_eq!(
        Appearance::from_settings(&schema.defaults()),
        appearance("achart", &[], ModeSetting::System),
        "defaults resolve to the app's bundled theme"
    );
}

#[test]
fn appearance_reset_clears_only_appearance_settings() {
    const OTHER: StaticGroup = StaticGroup {
        label: "General",
        fields: &[StaticField::bool("grid", "Grid", false)],
    };
    const CUSTOM_FIELDS: [StaticField; 3] = appearance_fields("achart");
    const CUSTOM_APPEARANCE: StaticGroup = StaticGroup {
        label: "Appearance",
        fields: &CUSTOM_FIELDS,
    };
    const SCHEMA: StaticSettingsSchema = StaticSettingsSchema {
        groups: &[CUSTOM_APPEARANCE, OTHER],
    };
    let schema = SCHEMA.to_schema();
    let folder = empty_folder("appearance-reset");
    let path = folder.join("preferences.toml");
    let mut preferences = Preferences::open(&path).unwrap();

    // Resetting when nothing is saved writes no file.
    Appearance::reset(&mut preferences).unwrap();
    assert!(
        !path.exists(),
        "resetting unsaved preferences writes no file"
    );

    preferences.set_app_value(&schema, "grid", true).unwrap();
    preferences
        .set_app_value(&schema, THEME_SETTING, "stone")
        .unwrap();
    preferences
        .set_app_value(&schema, OVERLAYS_SETTING, "red-up")
        .unwrap();
    preferences
        .set_app_value(&schema, MODE_SETTING, "dark")
        .unwrap();

    Appearance::reset(&mut preferences).unwrap();
    let reopened = Preferences::open(&path).unwrap();
    let app = reopened.app(&schema);
    assert_eq!(
        Appearance::from_settings(&app),
        appearance("achart", &[], ModeSetting::System),
        "appearance falls back to the schema's bundled default"
    );
    assert_eq!(
        app.bool("grid"),
        Ok(true),
        "unrelated app settings stay untouched"
    );

    // Resetting again after clearing is a no-op.
    Appearance::reset(&mut preferences).unwrap();

    // Resetting when only one of the three appearance settings is saved still clears it.
    preferences
        .set_app_value(&schema, THEME_SETTING, "stone")
        .unwrap();
    Appearance::reset(&mut preferences).unwrap();
    let reopened = Preferences::open(&path).unwrap();
    assert_eq!(
        Appearance::from_settings(&reopened.app(&schema)),
        appearance("achart", &[], ModeSetting::System),
        "single saved appearance setting is cleared"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn theme_files_resolves_default_appearance_from_settings() {
    let base_files = ThemeFiles::beside(Path::new("data/preferences.toml"), None);
    assert_eq!(
        base_files.default_theme(),
        "default",
        "no bundled folder defaults to engine default"
    );
    assert_eq!(
        base_files.default_appearance(),
        appearance("default", &[], ModeSetting::System),
        "default appearance with no bundled folder"
    );

    let no_default = base_files
        .clone()
        .with_bundled(BundledThemes::new("assets/themes"));
    assert_eq!(
        no_default.default_theme(),
        "default",
        "bundled folder with no named default keeps engine default"
    );

    let files = base_files.with_bundled(BundledThemes::with_default("assets/themes", "achart"));
    assert_eq!(
        files.default_theme(),
        "achart",
        "named bundled default wins"
    );
    assert_eq!(
        files.default_appearance(),
        appearance("achart", &[], ModeSetting::System),
        "default appearance uses the bundled default"
    );

    assert_eq!(
        files.appearance(&Settings::new()),
        appearance("achart", &[], ModeSetting::System),
        "empty settings resolve to the bundled default"
    );
    assert_eq!(
        files.appearance(&Settings::new().with(THEME_SETTING, "default")),
        appearance("achart", &[], ModeSetting::System),
        "saved `default` resolves to the bundled default"
    );
    assert_eq!(
        files.appearance(&Settings::new().with(THEME_SETTING, "dark")),
        appearance("achart", &[], ModeSetting::Dark),
        "migrated pre-ADR-0060 `dark` resolves to bundled default in dark mode"
    );
    assert_eq!(
        files.appearance(&Settings::new().with(THEME_SETTING, "color-blind")),
        appearance("achart", &["color-blind"], ModeSetting::Light),
        "migrated pre-ADR-0060 `color-blind` resolves to bundled default with overlay"
    );
    assert_eq!(
        files.appearance(
            &Settings::new()
                .with(THEME_SETTING, "stone")
                .with(OVERLAYS_SETTING, "red-up")
                .with(MODE_SETTING, "light"),
        ),
        appearance("stone", &["red-up"], ModeSetting::Light),
        "an explicit theme choice stays as picked"
    );
}
