//! Checks a node's settings against its plugin's schema, and describes the form an app shows
//! for them (ADR 0040).

use achart_abi::settings_schema::{Field, FieldKind, Problem};
use achart_abi::{Setting, Settings, SettingsSchema};
use achart_core::{NodeError, Schema};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Decodes a node's `settings`, the bytes of its description, and checks them against its
/// plugin's `schema`. An app's factory calls it before it starts the plugin, so settings that
/// don't fit are refused with an error that names each one, instead of whatever the plugin's
/// Init says.
///
/// # Errors
///
/// If the bytes aren't [`Settings`], or the settings don't fit the schema
/// ([`SettingsSchema::check`]).
pub fn check_settings(schema: &SettingsSchema, settings: &[u8]) -> Result<Settings, NodeError> {
    let decoded = Settings::decode(settings).map_err(|error| NodeError {
        message: format!("the settings don't decode: {error}"),
    })?;
    schema.check(&decoded).map_err(|invalid| NodeError {
        message: format!("{invalid}"),
    })?;
    Ok(decoded)
}

/// A form for a node's settings, which a UI draws with its own widgets: a section for each of
/// the schema's groups, holding an entry for each field.
///
/// The form is built from settings and thrown away: a UI that changes a value sets it in the
/// settings with [`Settings::with`] and builds the form again, and "reset to defaults" builds
/// it from [`SettingsSchema::defaults`]. A settings change replaces the node (ADR 0008).
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsForm<'a> {
    /// One section for each group, in the schema's order.
    pub sections: Vec<FormSection<'a>>,
    /// The names of the settings the schema doesn't have, in byte order. A form has nowhere to
    /// show them, and [`check_settings`] refuses them.
    pub unknown: Vec<String>,
}

/// The fields of one group.
#[derive(Clone, Debug, PartialEq)]
pub struct FormSection<'a> {
    /// The group's label, such as `Inputs`.
    pub label: &'a str,
    /// One entry for each field, in the schema's order.
    pub entries: Vec<FormEntry<'a>>,
}

/// One field, with the value to show.
#[derive(Clone, Debug, PartialEq)]
pub struct FormEntry<'a> {
    /// The field, whose kind says which widget to draw and its limits.
    pub field: &'a Field,
    /// The setting's value, or the field's default if it isn't set.
    pub value: Setting,
    /// What is wrong with the setting, for the UI to show beside it. A missing setting shows
    /// its default with [`Problem::Missing`], which a UI can show as a note that the default
    /// will be used once the settings are saved with it.
    pub problem: Option<Problem>,
    /// For a column field, the names of the input's columns of the types it takes, which a UI
    /// offers to pick from. Empty for other kinds, and when the form has no input.
    pub columns: Vec<&'a str>,
}

impl<'a> SettingsForm<'a> {
    /// The form for `settings`, a node's settings of a plugin with `schema`.
    ///
    /// `input` is the schema of the output wired, or about to be wired, to the node's input,
    /// whose columns a column field offers. Without one, a UI lets the user type a column's
    /// name.
    #[must_use]
    pub fn new(schema: &'a SettingsSchema, settings: &Settings, input: Option<&'a Schema>) -> Self {
        let sections = schema
            .groups
            .iter()
            .map(|group| FormSection {
                label: &group.label,
                entries: group
                    .fields
                    .iter()
                    .map(|field| entry(field, settings, input))
                    .collect(),
            })
            .collect();
        let unknown = schema.unknown(settings).map(String::from).collect();
        Self { sections, unknown }
    }
}

fn entry<'a>(field: &'a Field, settings: &Settings, input: Option<&'a Schema>) -> FormEntry<'a> {
    let value = settings.get(&field.name);
    FormEntry {
        field,
        value: value.cloned().unwrap_or_else(|| field.default_value()),
        problem: field.check(value).err(),
        columns: input.map_or_else(Vec::new, |input| columns_for(field, input)),
    }
}

/// The names of `input`'s columns that `field` may name, if it is a column field.
fn columns_for<'a>(field: &Field, input: &'a Schema) -> Vec<&'a str> {
    let FieldKind::Column { types, .. } = &field.kind else {
        return Vec::new();
    };
    input
        .columns
        .iter()
        .filter(|column| types.is_empty() || types.contains(&column.column_type))
        .map(|column| column.name.as_str())
        .collect()
}

#[cfg(test)]
mod tests;
