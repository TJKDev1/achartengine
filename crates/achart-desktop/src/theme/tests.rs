use achart_host::settings_schema::{FieldKind, StaticSettingsSchema};

use super::*;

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
    assert_eq!(schema.check(), Ok(()));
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
