//! Checks a node's settings against its plugin's schema, and describes the form an app shows
//! for them (ADR 0040), or for one layer of their stack (ADR 0062).

use achart_abi::settings_schema::{Field, FieldKind, Importance, Problem, same_setting};
use achart_abi::{Setting, Settings, SettingsCodec, SettingsSchema};
use achart_core::{NodeError, Schema};

use crate::settings_stack::{LayerValues, Resolved, Source};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Decodes a node's `settings`, the bytes of its description, and checks them against its
/// plugin's `schema`. An app's factory calls it before it starts the plugin, so settings that
/// don't fit are refused with an error that names each one, instead of whatever the plugin's
/// Init says.
///
/// Plugin tokens `{plugin/<plugin>/<token>}` aren't accepted without a plugin id; use
/// [`check_settings_for`] when checking settings for a plugin.
///
/// # Errors
///
/// If the bytes aren't [`Settings`], or the settings don't fit the schema
/// ([`SettingsSchema::check`]).
pub fn check_settings(schema: &SettingsSchema, settings: &[u8]) -> Result<Settings, NodeError> {
    check_settings_for(schema, settings, None)
}

/// As [`check_settings`], accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}` in colour
/// and line-style fields when `plugin` is `Some`.
///
/// # Errors
///
/// As [`check_settings`].
pub fn check_settings_for(
    schema: &SettingsSchema,
    settings: &[u8],
    plugin: Option<&str>,
) -> Result<Settings, NodeError> {
    let decoded = Settings::decode(settings).map_err(|error| NodeError {
        message: format!("the settings don't decode: {error}"),
    })?;
    schema
        .check_for(&decoded, plugin)
        .map_err(|invalid| NodeError {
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
///
/// [`for_layer`](Self::for_layer) builds it for one layer of a stack, the **target** the user
/// edits: a change sets the value in the target, and a reset removes it from the target.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsForm<'a> {
    /// One section for each group that has a field in the view, in the schema's order.
    pub sections: Vec<FormSection<'a>>,
    /// The names of the settings the schema doesn't have, in byte order. A form has nowhere to
    /// show them, and [`check_settings`] refuses them.
    pub unknown: Vec<String>,
    /// Whether the user can edit the target.
    pub target: TargetState,
    /// The plugin id whose own tokens `{plugin/<plugin>/<token>}` are accepted, if any.
    plugin: Option<String>,
}

/// Whether the user can edit a form's target layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetState {
    /// The values could be read, after any migration, and a change sets one in the target.
    Editable,
    /// The target was written for this settings version, newer than the schema's. The form
    /// warns that it waits for a newer version of the plugin, and doesn't let the user edit it.
    Newer(u32),
    /// The target's bytes are too large or don't decode, so the form doesn't let the user edit
    /// it, and a save keeps them as they are.
    Unreadable,
}

/// Which fields a form shows (ADR 0062).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// The [`Importance::Primary`] fields.
    Primary,
    /// Every field. The app keeps the [`Importance::Advanced`] ones behind a switch.
    Full,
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
    /// Where the value came from.
    pub source: Source,
    /// Whether the target holds a value of its own, which an app shows as a dot with a reset.
    pub own: bool,
    /// The layer above the target whose value wins, so "every chart" can show that this chart
    /// overrides it.
    pub overridden_by: Option<usize>,
    /// Whether the field's `when` holds for the value of the field it depends on. A form hides
    /// or dims a field that doesn't apply, and its value still reaches the plugin.
    pub applies: bool,
}

impl<'a> SettingsForm<'a> {
    /// The form for `settings`, a node's settings of a plugin with `schema`.
    ///
    /// `input` is the schema of the output wired, or about to be wired, to the node's input,
    /// whose columns a column field offers. Without one, a UI lets the user type a column's
    /// name.
    ///
    /// The settings are a single layer at index 0, the target: an entry's source is that layer
    /// if it holds a value that fits, and the base otherwise. The form shows every field.
    #[must_use]
    pub fn new(schema: &'a SettingsSchema, settings: &Settings, input: Option<&'a Schema>) -> Self {
        Self::new_for(schema, settings, input, None)
    }

    /// As [`new`](Self::new), accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}` in
    /// colour and line-style fields when `plugin` is `Some`.
    #[must_use]
    pub fn new_for(
        schema: &'a SettingsSchema,
        settings: &Settings,
        input: Option<&'a Schema>,
        plugin: Option<&str>,
    ) -> Self {
        let shown = schema.fill_defaults(settings.clone());
        let sections = sections(schema, View::Full, |field| {
            let value = settings.get(&field.name);
            let problem = field.check_for(value, plugin).err();
            FormEntry {
                field,
                value: value.cloned().unwrap_or_else(|| field.default_value()),
                source: if value.is_some() && problem.is_none() {
                    Source::Layer(0)
                } else {
                    Source::Base
                },
                problem,
                columns: columns(field, input),
                own: value.is_some(),
                overridden_by: None,
                applies: applies(field, &shown),
            }
        });
        let unknown = schema.unknown(settings).map(String::from).collect();
        Self {
            sections,
            unknown,
            target: TargetState::Editable,
            plugin: plugin.map(String::from),
        }
    }

    /// The plugin id whose own tokens `{plugin/<plugin>/<token>}` this form accepts, if any.
    #[must_use]
    pub fn plugin(&self) -> Option<&str> {
        self.plugin.as_deref()
    }

    /// The form for the layer at index `target` of the stack `resolved` resolved from, showing
    /// the fields of `view`. Each entry shows the resolved value, and its problem is what is
    /// wrong with the target's own value. A target index past the stack holds no values.
    ///
    /// `input` is as for [`new`](Self::new).
    #[must_use]
    pub fn for_layer(
        schema: &'a SettingsSchema,
        resolved: &Resolved,
        target: usize,
        view: View,
        input: Option<&'a Schema>,
    ) -> Self {
        let plugin = resolved.plugin();
        let values = resolved.layer(target).map(|layer| &layer.values);
        let own_values = match values {
            Some(LayerValues::Applied(values)) => Some(values),
            Some(LayerValues::Newer(_) | LayerValues::Unreadable) | None => None,
        };
        let sections = sections(schema, view, |field| {
            let own = own_values.and_then(|values| values.get(&field.name));
            let source = resolved.source(&field.name);
            FormEntry {
                field,
                value: resolved
                    .settings
                    .get(&field.name)
                    .cloned()
                    .unwrap_or_else(|| field.default_value()),
                problem: own.and_then(|value| field.check_for(Some(value), plugin).err()),
                columns: columns(field, input),
                source,
                own: own.is_some(),
                overridden_by: match source {
                    Source::Layer(layer) if layer > target => Some(layer),
                    Source::Layer(_) | Source::Base => None,
                },
                applies: applies(field, &resolved.settings),
            }
        });
        let unknown = own_values.map_or_else(Vec::new, |values| {
            schema.unknown(values).map(String::from).collect()
        });
        let target = match values {
            Some(LayerValues::Applied(_)) | None => TargetState::Editable,
            Some(LayerValues::Newer(version)) => TargetState::Newer(*version),
            Some(LayerValues::Unreadable) => TargetState::Unreadable,
        };
        Self {
            sections,
            unknown,
            target,
            plugin: plugin.map(String::from),
        }
    }
}

/// A section for each of `schema`'s groups with a field in `view`, with `entry` for each such
/// field.
fn sections<'a>(
    schema: &'a SettingsSchema,
    view: View,
    mut entry: impl FnMut(&'a Field) -> FormEntry<'a>,
) -> Vec<FormSection<'a>> {
    schema
        .groups
        .iter()
        .filter_map(|group| {
            let entries: Vec<FormEntry<'a>> = group
                .fields
                .iter()
                .filter(|field| in_view(field, view))
                .map(&mut entry)
                .collect();
            (!entries.is_empty()).then_some(FormSection {
                label: &group.label,
                entries,
            })
        })
        .collect()
}

fn in_view(field: &Field, view: View) -> bool {
    match view {
        View::Primary => field.importance == Importance::Primary,
        View::Full => true,
    }
}

/// Whether `field`'s `when` holds for the value `settings` holds for the field it depends on. A
/// field without one always applies.
fn applies(field: &Field, settings: &Settings) -> bool {
    field.when.as_ref().is_none_or(|when| {
        settings
            .get(&when.field)
            .is_some_and(|value| when.values.iter().any(|listed| same_setting(listed, value)))
    })
}

fn columns<'a>(field: &Field, input: Option<&'a Schema>) -> Vec<&'a str> {
    input.map_or_else(Vec::new, |input| columns_for(field, input))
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
