//! The dash tokens of ADR 0061, which a line names so a theme can tell lines apart by dashes
//! where another uses hue.

/// A named dash pattern of the theme, `"none"` for a solid line.
///
/// Names start with `dash.`. The base draws every one solid; the `color-blind` layer and themes
/// such as one for print set them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DashToken {
    /// Grid lines.
    Grid,
    /// The crosshair's lines.
    Crosshair,
    /// Drawings such as trendlines, unless the user picked a line style for one.
    Drawing,
    /// The first line a series or indicator draws.
    Series1,
    /// The second line.
    Series2,
    /// The third line.
    Series3,
    /// The fourth line.
    Series4,
    /// The fifth line.
    Series5,
    /// The sixth line.
    Series6,
    /// The seventh line.
    Series7,
    /// The eighth line.
    Series8,
}

impl DashToken {
    /// Every dash token, in the order theme files list them.
    pub const ALL: [Self; 11] = [
        Self::Grid,
        Self::Crosshair,
        Self::Drawing,
        Self::Series1,
        Self::Series2,
        Self::Series3,
        Self::Series4,
        Self::Series5,
        Self::Series6,
        Self::Series7,
        Self::Series8,
    ];

    /// The token's name, such as `dash.grid`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Grid => "dash.grid",
            Self::Crosshair => "dash.crosshair",
            Self::Drawing => "dash.drawing",
            Self::Series1 => "dash.series-1",
            Self::Series2 => "dash.series-2",
            Self::Series3 => "dash.series-3",
            Self::Series4 => "dash.series-4",
            Self::Series5 => "dash.series-5",
            Self::Series6 => "dash.series-6",
            Self::Series7 => "dash.series-7",
            Self::Series8 => "dash.series-8",
        }
    }

    /// The token called `name`, if there is one.
    #[must_use]
    pub const fn from_name(name: &str) -> Option<Self> {
        let mut tokens: &[Self] = &Self::ALL;
        while let [token, rest @ ..] = tokens {
            if super::tokens::same_bytes(token.name().as_bytes(), name.as_bytes()) {
                return Some(*token);
            }
            tokens = rest;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::DashToken;

    #[test]
    fn dash_tokens_are_found_by_their_names() {
        let names = DashToken::ALL.map(DashToken::name);
        assert_eq!(
            names,
            [
                "dash.grid",
                "dash.crosshair",
                "dash.drawing",
                "dash.series-1",
                "dash.series-2",
                "dash.series-3",
                "dash.series-4",
                "dash.series-5",
                "dash.series-6",
                "dash.series-7",
                "dash.series-8",
            ]
        );
        for token in DashToken::ALL {
            assert_eq!(DashToken::from_name(token.name()), Some(token), "{token:?}");
        }
        assert_eq!(DashToken::from_name("dash.series-9"), None, "not a token");
    }
}
