//! A page's settings for a node or a series, typed by the kind's schema (ADR 0040).

use achart_core::settings::{StaticFieldKind, StaticSettingsSchema};
use achart_core::{Setting, Settings};
use achart_web::WebError;

use crate::kinds;
use crate::value::{Value, whole_number};

/// The settings of `kind`: its defaults, with the settings in `given` in their place. `given`
/// is flat, a setting's name and then its value for each setting, as the wrapper writes an
/// object's entries.
///
/// A JS number can't tell `20` from `20.0`, so the kind's schema says which a setting holds:
/// an integer setting takes a whole number, an `f64` setting any number. Colours, columns,
/// choices and line styles are strings.
///
/// # Errors
///
/// A message for the page if the package has no `kind`, `given` doesn't pair names with values,
/// a name isn't one of its settings, or a value isn't of its setting's type.
pub(crate) fn settings_for(kind: &str, given: Vec<Value>) -> Result<Settings, String> {
    let Some(schema) = kinds::settings_of(kind) else {
        return Err(WebError::UnknownKind(kind.to_owned()).to_string());
    };
    let mut settings = schema.defaults();
    let mut given = given.into_iter();
    while let Some(name) = given.next() {
        let Some(name) = name.into_text() else {
            return Err("settings are a name and then its value, for each setting".to_owned());
        };
        let Some(field) = field_kind(&schema, &name) else {
            return Err(format!("`{kind}` has no setting `{name}`"));
        };
        let Some(setting) = given.next().and_then(|value| setting_of(field, value)) else {
            return Err(format!(
                "the setting `{name}` of `{kind}` takes {}",
                what_it_takes(field)
            ));
        };
        settings = settings.with(name, setting);
    }
    Ok(settings)
}

/// What the setting `name` of `schema` holds.
fn field_kind(schema: &StaticSettingsSchema, name: &str) -> Option<StaticFieldKind> {
    schema
        .groups
        .iter()
        .flat_map(|group| group.fields)
        .find(|field| field.name == name)
        .map(|field| field.kind)
}

/// `value` as a setting that holds `kind`, or `None` if it isn't of that type.
fn setting_of(kind: StaticFieldKind, value: Value) -> Option<Setting> {
    match kind {
        StaticFieldKind::Int { .. } => value.number().and_then(whole_number).map(Setting::Int),
        StaticFieldKind::F64 { .. } => value.number().map(Setting::F64),
        StaticFieldKind::Bool { .. } => value.boolean().map(Setting::Bool),
        StaticFieldKind::Text { .. }
        | StaticFieldKind::Choice { .. }
        | StaticFieldKind::Colour { .. }
        | StaticFieldKind::LineStyle { .. }
        | StaticFieldKind::Column { .. } => value.into_text().map(Setting::Str),
    }
}

/// What a setting that holds `kind` takes, for an error message.
fn what_it_takes(kind: StaticFieldKind) -> &'static str {
    match kind {
        StaticFieldKind::Int { .. } => "a whole number",
        StaticFieldKind::F64 { .. } => "a number",
        StaticFieldKind::Bool { .. } => "true or false",
        StaticFieldKind::Text { .. }
        | StaticFieldKind::Choice { .. }
        | StaticFieldKind::Colour { .. }
        | StaticFieldKind::LineStyle { .. }
        | StaticFieldKind::Column { .. } => "a string",
    }
}

#[cfg(test)]
mod tests;
