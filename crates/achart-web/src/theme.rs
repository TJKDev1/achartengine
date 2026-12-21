//! The theme a session draws with: layers a page gives as the text of theme files, the mode, and
//! reduced motion (ADR 0060, ADR 0061, ADR 0068).

use std::fmt;

use achart_draw::theme::{
    BuiltIn, FileError, Layer, Mode, Modes, Theme, ThemeFile, Token, Warning,
};

/// A layer a page gives as a theme file's text, with the name another layer's `base` calls it
/// by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemeText<'a> {
    /// The layer's name, which a `base` higher in the stack may give.
    pub name: &'a str,
    /// The theme file's text.
    pub text: &'a str,
}

/// Something wrong with a theme that the chart draws around, from [`Theme::warnings`], for the
/// page to show if it wants.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeWarning {
    /// The page's layer it is about, counted from 0 at the bottom of the stack it gave, or `None`
    /// if it is about no one layer, such as two colours with too little contrast.
    pub layer: Option<usize>,
    /// The token it is about, if one.
    pub token: Option<Token>,
    /// What is wrong.
    pub message: String,
}

/// Why a session refused a stack of theme layers. It keeps the theme it had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeError {
    /// A layer isn't a theme file.
    File {
        /// The layer, counted from 0 at the bottom.
        layer: usize,
        /// What is wrong with it.
        error: FileError,
    },
    /// A layer's `base` names neither the built-in theme the stack lies on, which the bottom
    /// layer's `base` picks, nor a layer below it. A page has no folder of themes to look other
    /// names up in.
    Base {
        /// The layer, counted from 0 at the bottom.
        layer: usize,
        /// The name its `base` gives.
        base: String,
    },
}

impl fmt::Display for ThemeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File { layer, error } => write!(f, "theme layer {layer} {error}"),
            Self::Base { layer, base } => write!(
                f,
                "theme layer {layer} builds on `{base}`, which is neither the built-in theme \
                 the stack lies on nor a layer below it"
            ),
        }
    }
}

impl std::error::Error for ThemeError {}

/// The parsed stack, ready to move into the session's theme.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ThemeLayers {
    layers: Vec<Layer>,
    /// How many built-in layers lie under the page's first layer.
    pub(crate) under: usize,
    /// The mode fixed by the page's stack, if any.
    pub(crate) fixed: Option<Mode>,
}

impl ThemeLayers {
    /// Reads `texts`, bottom first.
    ///
    /// The bottom layer's `base`, `default` without one, picks the built-in theme the stack lies
    /// on. A higher layer's `base` must name that built-in theme or a layer below it, and puts
    /// nothing under the layer: the layers below are already there. The topmost layer that gives
    /// `modes` fixes the mode, unless they are `both`; without one, a built-in theme with one
    /// mode fixes it.
    ///
    /// # Errors
    ///
    /// [`ThemeError::File`] for the first layer that isn't a theme file, and
    /// [`ThemeError::Base`] for the first `base` that names neither.
    pub(crate) fn read(texts: &[ThemeText<'_>]) -> Result<Self, ThemeError> {
        let mut builtin = BuiltIn::Default;
        let mut stack = Self::default();
        let mut bad_base = None;
        for (layer, given) in texts.iter().enumerate() {
            let file = ThemeFile::parse(given.name, given.text)
                .map_err(|error| ThemeError::File { layer, error })?;
            // A later file error takes precedence over a bad base.
            if bad_base.is_some() {
                continue;
            }
            if layer == 0 {
                let base = file.base.as_deref().unwrap_or(BuiltIn::Default.name());
                let Some(named) = BuiltIn::from_name(base) else {
                    bad_base = Some(ThemeError::Base {
                        layer,
                        base: base.to_owned(),
                    });
                    continue;
                };
                builtin = named;
                stack.layers = builtin.layers();
                stack.under = stack.layers.len();
                stack.fixed = builtin.only_mode();
            } else if let Some(base) = file.base
                && base != builtin.name()
                && !texts
                    .get(..layer)
                    .unwrap_or_default()
                    .iter()
                    .any(|lower| lower.name == base)
            {
                bad_base = Some(ThemeError::Base { layer, base });
            }
            if let Some(modes) = file.modes {
                stack.fixed = match modes {
                    Modes::Light => Some(Mode::Light),
                    Modes::Dark => Some(Mode::Dark),
                    Modes::Both => None,
                };
            }
            stack.layers.push(file.layer);
        }
        bad_base.map_or(Ok(stack), Err)
    }

    /// The session owns the stack once, including any plugin overrides.
    pub(crate) fn into_theme(mut self, mode: Mode, reduced_motion: bool) -> Theme {
        if reduced_motion {
            self.layers.push(Layer::reduced_motion());
        }
        Theme::from_layers(self.fixed.unwrap_or(mode), self.layers)
    }
}

/// Number the page's layers from zero, skipping the built-in ones underneath.
pub(crate) fn warnings(theme: &Theme, under: usize) -> Vec<ThemeWarning> {
    let raw = theme.warnings();
    let mut out = Vec::with_capacity(raw.len());
    for warning in raw {
        out.push(ThemeWarning {
            layer: layer_of(warning).and_then(|index| index.checked_sub(under)),
            token: token_of(warning),
            message: message(warning),
        });
    }
    out
}

/// The layer of the theme `warning` is about, if one.
fn layer_of(warning: &Warning) -> Option<usize> {
    match warning {
        Warning::Dropped { layer, .. }
        | Warning::BaseFailed { layer, .. }
        | Warning::Unused { layer, .. }
        | Warning::Skipped { layer, .. }
        | Warning::BadValue { layer, .. }
        | Warning::Renamed { layer, .. } => Some(*layer),
        Warning::MarksTooClose { layer } => *layer,
        Warning::FlatLadder { .. } | Warning::LowContrast { .. } => None,
    }
}

/// The token `warning` is about, if one: the one a layer set, or the one in front.
fn token_of(warning: &Warning) -> Option<Token> {
    match warning {
        Warning::Dropped { token, .. } | Warning::BadValue { token, .. } => Some(*token),
        Warning::BaseFailed { set, .. } => Some(*set),
        Warning::Renamed { new, .. } => Some(*new),
        Warning::LowContrast { front, .. } => Some((*front).into()),
        Warning::Unused { .. }
        | Warning::Skipped { .. }
        | Warning::FlatLadder { .. }
        | Warning::MarksTooClose { .. } => None,
    }
}

/// What is wrong, in words for the page's author.
fn message(warning: &Warning) -> String {
    match warning {
        Warning::Dropped {
            mode,
            token,
            reason,
            ..
        } => {
            let mode = mode
                .map(|mode| format!(" in {mode} mode"))
                .unwrap_or_default();
            format!(
                "`{}`{mode} is left out, so a value below is used: {reason}",
                token.name()
            )
        }
        Warning::BaseFailed {
            token, set, reason, ..
        } => format!(
            "with `{}` as set here, the base's value for `{}` fails, so it takes its own: \
             {reason}",
            set.name(),
            token.name()
        ),
        Warning::Unused { name, .. } => {
            format!("`{name}` is unused because no loaded plugin declares it")
        }
        Warning::Skipped { name, .. } => format!("`{name}` isn't a token, so it is skipped"),
        Warning::BadValue { token, value, .. } => format!(
            "`{value}` isn't a value for `{}`, so it is skipped",
            token.name()
        ),
        Warning::Renamed { old, new, .. } => {
            format!("`{old}` is the old name of `{}`", new.name())
        }
        Warning::FlatLadder { step } => format!(
            "surface step {step} lies too close to the step below it for a panel on it to show"
        ),
        Warning::MarksTooClose { .. } => "`color.live` and `color.paper` lie too close to each \
                                          other or to another colour"
            .to_owned(),
        Warning::LowContrast {
            front,
            back,
            ratio,
            minimum,
            ..
        } => format!(
            "`{}` on `{}` has a contrast of {}, under the {} that WCAG AA asks for",
            front.name(),
            back.name(),
            crate::error::fixed_f64(*ratio, 2),
            crate::error::plain_f64(*minimum),
        ),
    }
}

#[cfg(test)]
mod tests;
