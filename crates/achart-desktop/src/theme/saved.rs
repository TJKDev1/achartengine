//! A window's or a chart's theme layer as `workspace.json` keeps it (ADR 0060).

use std::collections::{BTreeMap, BTreeSet};

use achart_draw::theme::{Layer, Mode, Token, Value};
use achart_workspace::SavedTheme;

/// A window's or a chart's theme layer, with what its saved form held that the layer couldn't
/// read, which a save writes back as it was.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ThemeLayer {
    /// The layer the theme resolves.
    pub(crate) layer: Layer,
    /// The names that aren't tokens, such as a token of a newer engine, and
    /// the tokens whose values don't read, each with its value as it was saved.
    unread: SavedTheme,
}

impl ThemeLayer {
    /// A layer called `name` that sets nothing.
    pub(crate) fn new(name: &str) -> Self {
        Self {
            layer: Layer::new(name),
            unread: SavedTheme::new(),
        }
    }

    /// The layer `saved` holds, called `name`. A name that isn't a token is kept in
    /// [`Layer::skipped`], once and the first
    /// [`ThemeFile::MAX_NOTED`](achart_draw::theme::ThemeFile::MAX_NOTED) at most, as a theme
    /// file's reader skips a name it doesn't know, and a token whose value doesn't read in
    /// [`Layer::bad_values`], once. Both are kept as they were for the next save. A token's old
    /// name, as a name or in a value, reads as the token, and is kept in [`Layer::renamed`] for
    /// its warning.
    pub(crate) fn read(name: &str, saved: &SavedTheme) -> Self {
        let mut read = Self::new(name);
        let parts = [
            (None, &saved.values),
            (Some(Mode::Light), &saved.light),
            (Some(Mode::Dark), &saved.dark),
        ];
        for (mode, values) in parts {
            for (name, text) in values {
                if achart_draw::theme::is_plugin_token(name)
                    && let Ok(value) = Value::parse(text)
                {
                    read.layer.note_old_references(&value);
                    read.layer.plugin_values.insert((name.clone(), mode), value);
                    continue;
                }
                let token = read.layer.read_name(name);
                match token.map(|token| (token, Value::parse_for(token.kind(), text))) {
                    Some((token, Ok(value))) => {
                        read.layer.note_old_references(&value);
                        match mode {
                            None => read.layer.set(token, value),
                            Some(mode) => read.layer.set_for(mode, token, value),
                        }
                    }
                    Some((token, Err(_))) => {
                        bad_value(&mut read.layer, token, text);
                        read.keep(mode, name, text);
                    }
                    None => {
                        read.layer.skip(name);
                        read.keep(mode, name, text);
                    }
                }
            }
        }
        read
    }

    /// The layer as `workspace.json` keeps it: its values, and what it couldn't read for the
    /// names it doesn't set.
    pub(crate) fn saved(&self) -> SavedTheme {
        let mut saved = SavedTheme {
            values: with_unread(&self.layer.values, &self.unread.values),
            light: with_unread(&self.layer.light, &self.unread.light),
            dark: with_unread(&self.layer.dark, &self.unread.dark),
        };
        for ((name, mode), value) in self.layer.plugin_values.iter() {
            let part = match mode {
                None => &mut saved.values,
                Some(Mode::Light) => &mut saved.light,
                Some(Mode::Dark) => &mut saved.dark,
            };
            part.insert(name.clone(), value.to_string());
        }
        saved
    }

    /// Whether the layer sets nothing and there was nothing it couldn't read.
    pub(crate) fn is_empty(&self) -> bool {
        self.layer.is_empty() && self.unread.is_empty()
    }

    /// Replaces the layer with `layer`, under this one's name, so [`Theme::source`] names it as
    /// before. What the old one couldn't read stays for the next save, with its warnings, except
    /// for the tokens `layer` sets, whose new values replace it. A layer that sets nothing takes
    /// it all away.
    ///
    /// [`Theme::source`]: achart_draw::theme::Theme::source
    pub(crate) fn set(&mut self, layer: Layer) {
        if layer.is_empty() {
            *self = Self::new(&self.layer.name);
            return;
        }
        let sets: BTreeSet<Token> = [&layer.values, &layer.light, &layer.dark]
            .into_iter()
            .flat_map(BTreeMap::keys)
            .copied()
            .collect();
        let set_by_name = |name: &str| Token::from_name(name).is_some_and(|t| sets.contains(&t));
        for part in [
            &mut self.unread.values,
            &mut self.unread.light,
            &mut self.unread.dark,
        ] {
            part.retain(|name, _| !set_by_name(name));
        }
        let Layer {
            values,
            light,
            dark,
            plugin_values,
            skipped,
            bad_values,
            ..
        } = layer;
        let old = std::mem::take(&mut self.layer);
        let mut new = Layer {
            name: old.name,
            values,
            light,
            dark,
            plugin_values: old.plugin_values,
            skipped: old.skipped,
            bad_values: old.bad_values,
            renamed: old.renamed,
            trusted: old.trusted,
            about: old.about,
        };
        for name in &skipped {
            new.skip(name);
        }
        for ((name, mode), value) in plugin_values.iter() {
            // A bad override may still need a warning in another section.
            if self.unread_part(*mode).remove(name).is_some()
                && [&self.unread.values, &self.unread.light, &self.unread.dark]
                    .iter()
                    .all(|part| !part.contains_key(name))
            {
                new.skipped.retain(|skipped| skipped != name);
            }
            new.note_old_references(value);
            new.plugin_values
                .insert((name.clone(), *mode), value.clone());
        }
        new.bad_values.retain(|(token, _)| !sets.contains(token));
        for (token, text) in &bad_values {
            bad_value(&mut new, *token, text);
        }
        self.layer = new;
    }

    /// Keeps `name`'s `text` for `mode`, or for both modes, to write back.
    fn keep(&mut self, mode: Option<Mode>, name: &str, text: &str) {
        self.unread_part(mode)
            .insert(name.to_owned(), text.to_owned());
    }

    fn unread_part(&mut self, mode: Option<Mode>) -> &mut BTreeMap<String, String> {
        match mode {
            None => &mut self.unread.values,
            Some(Mode::Light) => &mut self.unread.light,
            Some(Mode::Dark) => &mut self.unread.dark,
        }
    }
}

/// `values` as strings, with the `unread` names they don't set.
fn with_unread(
    values: &BTreeMap<Token, Value>,
    unread: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut strings: BTreeMap<String, String> = values
        .iter()
        .map(|(token, value)| (token.name().to_owned(), value.to_string()))
        .collect();
    for (name, text) in unread {
        strings.entry(name.clone()).or_insert_with(|| text.clone());
    }
    strings
}

/// Keeps `token`'s `text` in `layer`'s bad values, unless the token is there already, so the list
/// holds at most one entry for each token.
fn bad_value(layer: &mut Layer, token: Token, text: &str) {
    let bad = &mut layer.bad_values;
    if !bad.iter().any(|(seen, _)| *seen == token) {
        bad.push((token, text.to_owned()));
    }
}

#[cfg(test)]
mod tests;
