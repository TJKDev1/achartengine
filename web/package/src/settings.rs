//! A page's settings for a node or a series, typed by the kind's schema (ADR 0040).

use achart_core::settings::{StaticFieldKind, StaticSettingsSchema};
use achart_core::{Setting, Settings};
use achart_web::WebError;

use crate::kinds;
use crate::value::{Value, whole_number};

/// The settings in `given`, typed by `kind`'s schema. `given` is flat, a setting's name and
/// then its value for each setting, as the wrapper writes an object's entries.
///
/// A JS number can't tell `20` from `20.0`, so the kind's schema says which a setting holds:
/// an integer setting takes a whole number, an `f64` setting any number. Colours, columns,
/// choices and line styles are strings. A name the schema lacks keeps its value's own type, a
/// number as an `f64`, for the session to refuse with the other settings that don't fit.
/// The session also fills in the defaults and checks the limits, as it does in the full build.
///
/// # Errors
///
/// A message for the page if the package has no `kind`, `given` doesn't pair names with values,
/// or a value isn't of its setting's type.
pub(crate) fn settings_for(kind: &str, given: Vec<Value>) -> Result<Settings, String> {
    let Some(schema) = kinds::settings_of(kind) else {
        return Err(WebError::UnknownKind(kind.to_owned()).to_string());
    };
    let mut settings = Settings::new();
    let mut given = given.into_iter();
    while let Some(name) = given.next() {
        let Some(name) = name.into_text() else {
            return Err("settings are a name and then its value, for each setting".to_owned());
        };
        let field = field_kind(&schema, &name);
        let value = given.next().unwrap_or(Value::Null);
        let setting = match field {
            Some(field) => setting_of(field, value),
            None => untyped(value),
        };
        let Some(setting) = setting else {
            let takes = field.map_or("a number, a string or true or false", what_it_takes);
            return Err(format!("the setting `{name}` of `{kind}` takes {takes}"));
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
        StaticFieldKind::Int { .. } => value.as_number().and_then(whole_number).map(Setting::Int),
        StaticFieldKind::F64 { .. } => value.as_number().map(Setting::F64),
        StaticFieldKind::Bool { .. } => value.as_bool().map(Setting::Bool),
        StaticFieldKind::Text { .. }
        | StaticFieldKind::Choice { .. }
        | StaticFieldKind::Colour { .. }
        | StaticFieldKind::LineStyle { .. }
        | StaticFieldKind::Column { .. } => value.into_text().map(Setting::Str),
    }
}

/// `value` as the setting of its own type, for a name the schema lacks.
fn untyped(value: Value) -> Option<Setting> {
    match value {
        Value::Bool(value) => Some(Setting::Bool(value)),
        Value::Number(number) => Some(Setting::F64(number)),
        Value::Text(text) => Some(Setting::Str(text)),
        Value::Null | Value::List(_) => None,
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
