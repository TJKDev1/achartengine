//! The theme as an app setting, which the user switches at run time (ADR 0056).
//!
//! The themes are `achart-draw`'s built-in ones (ADR 0060). The app puts [`APPEARANCE`] in its
//! settings schema, so the theme is saved with the rest of its
//! [`Preferences`](crate::Preferences) and shown on its settings page, reads the theme with
//! [`chosen_theme`], and returns it from
//! [`App::theme`](crate::App::theme) or [`MultiWindowApp::theme`](crate::MultiWindowApp::theme),
//! which every window draws with from its next frame on. Draw commands carry tokens, so
//! switching redraws without running a node.

use achart_abi::Settings;
use achart_draw::theme::BuiltIn;
use achart_host::settings_schema::{StaticChoice, StaticField, StaticGroup};

/// The name of the app setting that holds the theme's name, such as `dark`.
pub const THEME_SETTING: &str = "theme";

/// A settings group with the theme, a choice of the built-in light, dark and colour-blind themes
/// by name, for the app's settings schema. The default is dark.
pub const APPEARANCE: StaticGroup = StaticGroup {
    label: "Appearance",
    fields: &[StaticField::choice(
        THEME_SETTING,
        "Theme",
        "dark",
        &[
            StaticChoice {
                value: "light",
                label: "Light",
            },
            StaticChoice {
                value: "dark",
                label: "Dark",
            },
            StaticChoice {
                value: "color-blind",
                label: "Colour-blind safe",
            },
        ],
    )],
};

/// The built-in theme the app's `settings` pick, or the dark one if they name none.
#[must_use]
pub fn chosen_theme(settings: &Settings) -> BuiltIn {
    settings
        .str(THEME_SETTING)
        .ok()
        .and_then(BuiltIn::from_name)
        .unwrap_or(BuiltIn::Dark)
}

#[cfg(test)]
mod tests {
    use achart_host::settings_schema::{FieldKind, StaticSettingsSchema};

    use super::*;

    #[test]
    fn appearance_offers_the_built_in_themes_with_dark_chosen() {
        let schema = StaticSettingsSchema {
            groups: &[APPEARANCE],
        };
        assert_eq!(schema.check(), Ok(()));
        let schema = schema.to_schema();
        let Some(FieldKind::Choice { default, options }) =
            schema.field(THEME_SETTING).map(|field| &field.kind)
        else {
            panic!("the theme is a choice");
        };
        assert_eq!(default, BuiltIn::Dark.name());
        let values: Vec<_> = options.iter().map(|option| option.value.as_str()).collect();
        let names = [BuiltIn::Light, BuiltIn::Dark, BuiltIn::ColorBlind].map(BuiltIn::name);
        assert_eq!(values, names);
    }

    #[test]
    fn the_theme_comes_from_the_setting() {
        for expected in [BuiltIn::Light, BuiltIn::Dark, BuiltIn::ColorBlind] {
            let settings = Settings::new().with(THEME_SETTING, expected.name());
            assert_eq!(chosen_theme(&settings), expected);
        }
        assert_eq!(chosen_theme(&Settings::new()), BuiltIn::Dark, "no setting");
        let unknown = Settings::new().with(THEME_SETTING, "sepia");
        assert_eq!(chosen_theme(&unknown), BuiltIn::Dark, "an unknown name");
    }
}
