//! The theme's resolved lengths and durations, for code that lays out controls without the
//! whole theme, such as a panel plugin and the widget library (ADR 0063).

use alloc::collections::BTreeMap;
use alloc::string::String;

use super::{LengthToken, MotionToken, Theme};

/// Lengths in pixels and durations in milliseconds: the engine's tokens, and a plugin's own by
/// short name.
///
/// A panel plugin can't read the host's [`Theme`], so the host sends it the resolved values in
/// a Theme message, and the SDK keeps them here. An engine token the host doesn't send, as an
/// older host won't send a newer token, keeps the value the table started with. A plugin's
/// tokens live apart from the engine's, so a plugin token called `space.medium` can't replace
/// the engine's.
///
/// Values aren't checked, as with [`Length::Pixels`](crate::Length::Pixels).
#[derive(Clone, Debug, PartialEq)]
pub struct Lengths {
    // Ui compares this table on every event and copies it when measurements expire.
    // Engine tokens have consecutive discriminants, so their overrides fit inline.
    pixels: [Option<f32>; LengthToken::ALL.len()],
    millis: [Option<u32>; MotionToken::ALL.len()],
    /// The plugin's lengths, by short name.
    plugin_pixels: BTreeMap<String, f32>,
    /// The plugin's durations, by short name.
    plugin_millis: BTreeMap<String, u32>,
}

impl Lengths {
    /// The table of the engine's base values, with no plugin tokens.
    #[must_use]
    pub const fn base() -> Self {
        Self {
            pixels: [None; LengthToken::ALL.len()],
            millis: [None; MotionToken::ALL.len()],
            plugin_pixels: BTreeMap::new(),
            plugin_millis: BTreeMap::new(),
        }
    }

    /// The table of every engine length and duration in `theme`.
    #[must_use]
    pub fn from_theme(theme: &Theme) -> Self {
        let mut lengths = Self::base();
        for token in LengthToken::ALL {
            lengths.set_length(token, theme.length(token));
        }
        for token in MotionToken::ALL {
            lengths.set_duration(token, theme.motion(token));
        }
        lengths
    }

    /// The length of an engine token, in pixels.
    #[must_use]
    pub fn length(&self, token: LengthToken) -> f32 {
        self.pixels
            .get(token as usize)
            .copied()
            .flatten()
            .unwrap_or_else(|| base_pixels(token))
    }

    /// The duration of an engine token, in milliseconds.
    #[must_use]
    pub fn duration(&self, token: MotionToken) -> u32 {
        self.millis
            .get(token as usize)
            .copied()
            .flatten()
            .unwrap_or_else(|| base_millis(token))
    }

    /// Sets the length of an engine token, in pixels.
    pub fn set_length(&mut self, token: LengthToken, pixels: f32) {
        if let Some(value) = self.pixels.get_mut(token as usize) {
            *value = Some(pixels);
        }
    }

    /// Sets the duration of an engine token, in milliseconds.
    pub fn set_duration(&mut self, token: MotionToken, millis: u32) {
        if let Some(value) = self.millis.get_mut(token as usize) {
            *value = Some(millis);
        }
    }

    /// The plugin's length called `name`, in pixels, if the host sent it.
    #[must_use]
    pub fn plugin_length(&self, name: &str) -> Option<f32> {
        self.plugin_pixels.get(name).copied()
    }

    /// The plugin's duration called `name`, in milliseconds, if the host sent it.
    #[must_use]
    pub fn plugin_duration(&self, name: &str) -> Option<u32> {
        self.plugin_millis.get(name).copied()
    }

    /// Sets the plugin's length called `name`, in pixels.
    pub fn set_plugin_length(&mut self, name: impl Into<String>, pixels: f32) {
        self.plugin_pixels.insert(name.into(), pixels);
    }

    /// Sets the plugin's duration called `name`, in milliseconds.
    pub fn set_plugin_duration(&mut self, name: impl Into<String>, millis: u32) {
        self.plugin_millis.insert(name.into(), millis);
    }
}

/// The base's length for `token`, in pixels.
///
/// The base writes each length in terms of a knob, such as `8 * {knob.density}`, so only the
/// resolver reaches its value, and resolving the whole base costs every token's colour too. With
/// the knobs at their base value of 1, each length is the number before the knob, which these
/// copy. A test checks them against the resolved base in both modes, so the two can't drift.
const fn base_pixels(token: LengthToken) -> f32 {
    match token {
        LengthToken::SelectedOptionUnderlineWidth | LengthToken::HeadingRuleWidth => 0.0,
        LengthToken::ThinLineWidth => 1.0,
        LengthToken::IconLineWidth => 1.5,
        LengthToken::LineWidth
        | LengthToken::FocusWidth
        | LengthToken::DrawingWidth
        | LengthToken::SelectedRowMarkWidth
        | LengthToken::SmallRadius => 2.0,
        LengthToken::SmallSpace | LengthToken::MediumRadius => 4.0,
        LengthToken::MediumSpace | LengthToken::LargeRadius | LengthToken::PaletteRadius => 8.0,
        LengthToken::TextXs => 10.0,
        LengthToken::TextSm => 11.0,
        LengthToken::TextMd | LengthToken::ShadowOffset => 12.0,
        LengthToken::TextLg => 14.0,
        LengthToken::TextXl | LengthToken::LargeSpace | LengthToken::IconSize => 16.0,
        LengthToken::PaletteRowHeight => 24.0,
        LengthToken::ControlHeight => 28.0,
        LengthToken::ShadowBlur => 32.0,
        LengthToken::PaletteWidth => 560.0,
    }
}

/// The base's duration for `token`, in milliseconds, copied as [`base_pixels`] copies lengths.
const fn base_millis(token: MotionToken) -> u32 {
    match token {
        MotionToken::Fast => 100,
        MotionToken::Normal => 200,
        MotionToken::Slow => 300,
    }
}

/// The table of the engine's base values, [`Lengths::base`].
impl Default for Lengths {
    fn default() -> Self {
        Self::base()
    }
}

#[cfg(test)]
mod tests {
    #![expect(clippy::float_cmp, reason = "the lengths compared are exact in f32")]

    use super::{Lengths, base_millis, base_pixels};
    use crate::theme::{Layer, LengthToken, Mode, MotionToken, Theme, Value};

    /// A theme whose medium gap and fast duration differ from the base.
    fn changed_theme() -> Theme {
        let mut layer = Layer::new("changed");
        layer.set(LengthToken::MediumSpace, Value::parse("11.5").unwrap());
        layer.set(MotionToken::Fast, Value::parse("0").unwrap());
        Theme::new(Mode::Dark).with(layer)
    }

    #[test]
    fn the_copied_base_values_match_the_resolved_base() {
        for mode in Mode::ALL {
            let base = Theme::new(mode);
            for token in LengthToken::ALL {
                assert_eq!(
                    base_pixels(token),
                    base.length(token),
                    "{token:?} in {mode:?}"
                );
            }
            for token in MotionToken::ALL {
                assert_eq!(
                    base_millis(token),
                    base.motion(token),
                    "{token:?} in {mode:?}"
                );
            }
        }
    }

    #[test]
    fn the_base_table_has_the_base_values() {
        let base = Lengths::base();
        for token in LengthToken::ALL {
            assert_eq!(base.length(token), base_pixels(token), "{token:?}");
        }
        for token in MotionToken::ALL {
            assert_eq!(base.duration(token), base_millis(token), "{token:?}");
        }
        assert_eq!(Lengths::default(), base, "the default");
    }

    #[test]
    fn every_engine_token_has_its_own_override() {
        let mut lengths = Lengths::base();
        let pixels = LengthToken::ALL.into_iter().zip(1000_u16..);
        let millis = MotionToken::ALL.into_iter().zip(1000..);
        for (token, value) in pixels.clone() {
            lengths.set_length(token, f32::from(value));
        }
        for (token, value) in millis.clone() {
            lengths.set_duration(token, value);
        }
        for (token, value) in pixels {
            assert_eq!(lengths.length(token), f32::from(value), "{token:?}");
        }
        for (token, value) in millis {
            assert_eq!(lengths.duration(token), value, "{token:?}");
        }
    }

    #[test]
    fn a_table_from_a_theme_has_its_values() {
        let theme = changed_theme();
        let lengths = Lengths::from_theme(&theme);
        for token in LengthToken::ALL {
            assert_eq!(lengths.length(token), theme.length(token), "{token:?}");
        }
        for token in MotionToken::ALL {
            assert_eq!(lengths.duration(token), theme.motion(token), "{token:?}");
        }
        assert_eq!(lengths.length(LengthToken::MediumSpace), 11.5, "changed");
        assert_eq!(lengths.duration(MotionToken::Fast), 0, "reduced motion");
    }

    #[test]
    fn values_the_host_sends_replace_the_starting_ones() {
        let mut lengths = Lengths::base();
        lengths.set_length(LengthToken::MediumSpace, 11.5);
        lengths.set_duration(MotionToken::Fast, 0);
        assert_eq!(lengths.length(LengthToken::MediumSpace), 11.5, "a gap");
        assert_eq!(lengths.duration(MotionToken::Fast), 0, "a duration");
        let untouched = LengthToken::LargeSpace;
        assert_eq!(lengths.length(untouched), base_pixels(untouched), "kept");
    }

    #[test]
    fn a_plugins_own_tokens_go_by_short_name() {
        let mut lengths = Lengths::base();
        assert_eq!(lengths.plugin_length("readout-size"), None, "not sent yet");
        assert_eq!(lengths.plugin_duration("blink"), None, "not sent yet");
        lengths.set_plugin_length("readout-size", 28.0);
        lengths.set_plugin_duration("blink", 530);
        assert_eq!(
            lengths.plugin_length("readout-size"),
            Some(28.0),
            "a length"
        );
        assert_eq!(lengths.plugin_duration("blink"), Some(530), "a duration");
        assert_eq!(lengths.plugin_duration("readout-size"), None, "kept apart");
    }

    #[test]
    fn a_plugin_token_cant_replace_an_engine_token_of_the_same_name() {
        let mut lengths = Lengths::base();
        let gap = LengthToken::MediumSpace;
        lengths.set_plugin_length(gap.name(), 99.0);
        lengths.set_plugin_duration(MotionToken::Slow.name(), 1);
        assert_eq!(lengths.length(gap), base_pixels(gap), "the engine's gap");
        assert_eq!(
            lengths.duration(MotionToken::Slow),
            300,
            "the engine's duration"
        );
        assert_eq!(
            lengths.plugin_length(gap.name()),
            Some(99.0),
            "the plugin's"
        );
    }
}
