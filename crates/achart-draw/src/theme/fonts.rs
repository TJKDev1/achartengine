//! The font and weight tokens of ADR 0061, which text names instead of a font family or weight.
//!
//! A plugin never names a family, so its text doesn't depend on which fonts a machine has. The
//! frontend will match a font token's list of families against the fonts the app registered
//! (#87).

/// A named font of the theme: a list of families in order of preference, ending in a generic
/// one such as `ui` or `mono`.
///
/// Names start with `font.`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FontToken {
    /// The interface's text, `"Inter, ui"` by default.
    Ui,
    /// Text whose characters line up in columns, such as code, `"mono"` by default.
    Mono,
    /// The axis labels, the same as [`Ui`](Self::Ui) by default.
    Axis,
}

impl FontToken {
    /// Every font token.
    pub const ALL: [Self; 3] = [Self::Ui, Self::Mono, Self::Axis];

    /// The token's name, such as `font.ui`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ui => "font.ui",
            Self::Mono => "font.mono",
            Self::Axis => "font.axis",
        }
    }

    /// The token called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|token| token.name() == name)
    }
}

/// A family that stands for whichever fonts the app registered for it. Every font list ends in
/// one (ADR 0061).
///
/// The app registers each of its fonts for one of these, which is how the frontend knows which
/// font is a serif.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GenericFamily {
    /// The interface's fonts, `ui`.
    Ui,
    /// Fonts whose characters are all one width, `mono`.
    Mono,
    /// Fonts with serifs, `serif`.
    Serif,
}

impl GenericFamily {
    /// Every generic family.
    pub const ALL: [Self; 3] = [Self::Ui, Self::Mono, Self::Serif];

    /// The family's name in a font list, such as `mono`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ui => "ui",
            Self::Mono => "mono",
            Self::Serif => "serif",
        }
    }

    /// The generic family called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|family| family.name() == name)
    }
}

/// A named text weight of the theme, from 100 (thin) to 900 (black).
///
/// Names start with `weight.`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WeightToken {
    /// Body text, 400 by default.
    Text,
    /// Names and labels, such as a button's or a legend's, 500 by default.
    Label,
    /// Text that stands out, such as a heading, 600 by default.
    Strong,
    /// The text of a selected row or option, the same as [`Strong`](Self::Strong) by default.
    Selected,
}

impl WeightToken {
    /// Every weight token.
    pub const ALL: [Self; 4] = [Self::Text, Self::Label, Self::Strong, Self::Selected];

    /// The token's name, such as `weight.strong`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Text => "weight.text",
            Self::Label => "weight.label",
            Self::Strong => "weight.strong",
            Self::Selected => "weight.selected",
        }
    }

    /// The token called `name`, if there is one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|token| token.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::{FontToken, GenericFamily, WeightToken};

    #[test]
    fn generic_families_are_found_by_their_names() {
        assert_eq!(
            GenericFamily::ALL.map(GenericFamily::name),
            ["ui", "mono", "serif"]
        );
        for family in GenericFamily::ALL {
            assert_eq!(
                GenericFamily::from_name(family.name()),
                Some(family),
                "{family:?}"
            );
        }
        assert_eq!(
            GenericFamily::from_name("Inter"),
            None,
            "a family of its own"
        );
    }

    #[test]
    fn font_tokens_are_found_by_their_names() {
        let names = FontToken::ALL.map(FontToken::name);
        assert_eq!(names, ["font.ui", "font.mono", "font.axis"]);
        for token in FontToken::ALL {
            assert_eq!(FontToken::from_name(token.name()), Some(token), "{token:?}");
        }
        assert_eq!(FontToken::from_name("font.serif"), None, "not a token");
    }

    #[test]
    fn weight_tokens_are_found_by_their_names() {
        let names = WeightToken::ALL.map(WeightToken::name);
        assert_eq!(
            names,
            [
                "weight.text",
                "weight.label",
                "weight.strong",
                "weight.selected"
            ]
        );
        for token in WeightToken::ALL {
            assert_eq!(
                WeightToken::from_name(token.name()),
                Some(token),
                "{token:?}"
            );
        }
        assert_eq!(WeightToken::from_name("weight.bold"), None, "not a token");
    }
}
