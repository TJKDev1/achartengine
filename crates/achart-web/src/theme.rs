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

/// The layers a page gave, read: the built-in theme under them, their layers bottom first, and the
/// mode a layer's `modes` fixes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemeLayers {
    builtin: BuiltIn,
    layers: Vec<Layer>,
    /// The mode the topmost layer that gives `modes` fixes, or the built-in theme's only mode.
    fixed: Option<Mode>,
}

/// No layers: the engine's base, in the mode the page picks.
impl Default for ThemeLayers {
    fn default() -> Self {
        Self {
            builtin: BuiltIn::Default,
            layers: Vec::new(),
            fixed: None,
        }
    }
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
        let mut files = Vec::with_capacity(texts.len());
        for (layer, given) in texts.iter().enumerate() {
            let file = ThemeFile::parse(given.name, given.text)
                .map_err(|error| ThemeError::File { layer, error })?;
            files.push(file);
        }
        let bottom = files.first().and_then(|file| file.base.as_deref());
        let builtin = match bottom {
            None => BuiltIn::Default,
            Some(name) => BuiltIn::from_name(name).ok_or_else(|| ThemeError::Base {
                layer: 0,
                base: name.to_owned(),
            })?,
        };
        for (layer, file) in files.iter().enumerate().skip(1) {
            let Some(base) = file.base.as_deref() else {
                continue;
            };
            let below = texts.get(..layer).unwrap_or_default();
            if base != builtin.name() && !below.iter().any(|given| given.name == base) {
                return Err(ThemeError::Base {
                    layer,
                    base: base.to_owned(),
                });
            }
        }
        let fixed = files.iter().rev().find_map(|file| file.modes).map_or_else(
            || builtin.only_mode(),
            |modes| match modes {
                Modes::Light => Some(Mode::Light),
                Modes::Dark => Some(Mode::Dark),
                Modes::Both => None,
            },
        );
        let mut layers = Vec::with_capacity(files.len());
        for file in files {
            layers.push(file.layer);
        }
        Ok(Self {
            builtin,
            layers,
            fixed,
        })
    }

    /// The theme in `mode`, unless the layers fix another, with every duration 0 if
    /// `reduced_motion`.
    pub(crate) fn theme(&self, mode: Mode, reduced_motion: bool) -> Theme {
        let mut layers = self.builtin.layers();
        for layer in &self.layers {
            layers.push(layer.clone());
        }
        if reduced_motion {
            layers.push(Layer::reduced_motion());
        }
        Theme::from_layers(self.fixed.unwrap_or(mode), layers)
    }

    /// `theme`'s warnings, with each layer counted in the page's stack, as
    /// [`theme`](Self::theme) built it.
    pub(crate) fn warnings(&self, theme: &Theme) -> Vec<ThemeWarning> {
        // The built-in theme's layers lie under the page's, and the reduced-motion layer, which
        // sets only numbers, has nothing to warn about.
        let under = self.builtin.layers().len();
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
