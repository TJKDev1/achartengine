//! The theme as an app setting, which the user switches at run time (ADR 0056).
//!
//! The palettes are `achart-draw`'s (ADR 0039). The app puts [`APPEARANCE`] in its settings
//! schema, so the theme is saved with the rest of its [`Preferences`](crate::Preferences) and
//! shown on its settings page, reads the palette with [`palette`], and returns the theme from
//! [`App::theme`](crate::App::theme) or [`MultiWindowApp::theme`](crate::MultiWindowApp::theme),
//! which every window draws with from its next frame on. Draw commands carry tokens, so
//! switching redraws without running a node.

use achart_abi::Settings;
use achart_draw::theme::Palette;
use achart_host::settings_schema::{StaticChoice, StaticField, StaticGroup};

/// The name of the app setting that holds the palette's name, such as `dark`.
pub const THEME_SETTING: &str = "theme";

/// A settings group with the theme, a choice of every [`Palette`] by its name, for the app's
/// settings schema. The default is [`Palette::default`].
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

/// The palette the app's `settings` pick, or [`Palette::default`] if they name none.
#[must_use]
pub fn palette(settings: &Settings) -> Palette {
    settings
        .str(THEME_SETTING)
        .ok()
        .and_then(Palette::from_name)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use achart_host::settings_schema::{FieldKind, StaticSettingsSchema};

    use super::*;

    #[test]
    fn appearance_offers_every_palette_with_the_default_first_chosen() {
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
        assert_eq!(default, Palette::default().name());
        let values: Vec<_> = options.iter().map(|option| option.value.as_str()).collect();
        let names: Vec<_> = Palette::ALL.iter().map(|palette| palette.name()).collect();
        assert_eq!(values, names);
    }

    #[test]
    fn the_palette_comes_from_the_setting() {
        for expected in Palette::ALL {
            let settings = Settings::new().with(THEME_SETTING, expected.name());
            assert_eq!(palette(&settings), expected);
        }
        assert_eq!(palette(&Settings::new()), Palette::default());
        let unknown = Settings::new().with(THEME_SETTING, "sepia");
        assert_eq!(palette(&unknown), Palette::default());
        assert_ne!(Palette::default(), Palette::Light, "the fallback is tested");
    }
}
