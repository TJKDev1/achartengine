//! A window's or a chart's theme layer as `workspace.json` keeps it (ADR 0060).

use std::collections::BTreeMap;

use achart_draw::theme::{Layer, Mode, ThemeFile, Token, Value};
use achart_workspace::SavedTheme;

/// The layer `saved` holds, called `name`. A name that isn't a token, or whose value doesn't
/// read, is skipped and kept in [`Layer::skipped`], once and the first
/// [`ThemeFile::MAX_SKIPPED`] at most, as a theme file's reader skips a name it doesn't know.
pub(crate) fn layer(name: &str, saved: &SavedTheme) -> Layer {
    let mut layer = Layer::new(name);
    let parts = [
        (None, &saved.values),
        (Some(Mode::Light), &saved.light),
        (Some(Mode::Dark), &saved.dark),
    ];
    for (mode, values) in parts {
        for (token, value) in values {
            let read = Token::from_name(token).zip(Value::parse(value).ok());
            match (read, mode) {
                (Some((token, value)), None) => layer.set(token, value),
                (Some((token, value)), Some(mode)) => layer.set_for(mode, token, value),
                (None, _) => skip(&mut layer, token),
            }
        }
    }
    layer
}

/// Keeps `name` in `layer`'s skipped names, unless it's there already or the list is full.
fn skip(layer: &mut Layer, name: &str) {
    let skipped = &mut layer.skipped;
    if skipped.len() < ThemeFile::MAX_SKIPPED && !skipped.iter().any(|seen| seen == name) {
        skipped.push(name.to_owned());
    }
}

/// `layer`'s values as `workspace.json` keeps them. The names it skipped have no value to keep.
pub(crate) fn saved(layer: &Layer) -> SavedTheme {
    let strings = |values: &BTreeMap<Token, Value>| {
        values
            .iter()
            .map(|(token, value)| (token.name().to_owned(), value.to_string()))
            .collect()
    };
    SavedTheme {
        values: strings(&layer.values),
        light: strings(&layer.light),
        dark: strings(&layer.dark),
    }
}

#[cfg(test)]
mod tests;
