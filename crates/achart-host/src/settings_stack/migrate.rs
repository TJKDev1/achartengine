//! Migrates a layer's values from the settings version they were written for to the schema's,
//! with the steps the schema declares (ADR 0062).

use achart_abi::settings_schema::{Field, FieldKind, OutOfRange, Problem, Rename, Step, Transform};
use achart_abi::{Setting, Settings, SettingsSchema};
use alloc::string::String;
use alloc::vec::Vec;

/// What migrating a layer's values gives.
#[derive(Clone, Debug, PartialEq)]
pub enum Migration {
    /// The values as they mean in the schema's settings version, and the values dropped on the
    /// way. Values written for the schema's version come back as they were, unfit ones too.
    Current {
        /// The values after the steps.
        values: Settings,
        /// Each value dropped, in the order it was dropped.
        dropped: Vec<Dropped>,
    },
    /// The values were written for a newer settings version than the schema's. The layer is
    /// kept whole and not applied, and a save writes it back unchanged.
    Newer,
}

/// A value a migration dropped.
#[derive(Clone, Debug, PartialEq)]
pub struct Dropped {
    /// The setting's name when it was dropped.
    pub field: String,
    /// The value when it was dropped.
    pub value: Setting,
    /// Why it was dropped.
    pub reason: DropReason,
}

/// Why a migration dropped a value.
#[derive(Clone, Debug, PartialEq)]
pub enum DropReason {
    /// The step to settings version `step` resets the setting: its meaning changed.
    Reset {
        /// The version the step leads to.
        step: u32,
    },
    /// The layer is older than the oldest settings version the schema migrates from, so every
    /// value resets.
    TooOld {
        /// The oldest version the schema migrates from.
        oldest: u32,
    },
    /// The value doesn't fit the field after the steps, or the schema no longer has the setting
    /// ([`Problem::Unknown`]). A linear map that resets a result outside the limits drops the
    /// value before the map with the problem the result has.
    DoesNotFit(Problem),
}

/// Migrates `values`, written for settings `version`, to `schema`'s version.
///
/// A layer older than the oldest step resets entirely. Otherwise each step from `version` on
/// applies its renames, its transforms in order and its resets, and then every value that
/// doesn't fit the schema is dropped. The work is bounded by the values and the schema's steps,
/// which [`SettingsSchema::decode`] limits.
#[must_use]
pub fn migrate(schema: &SettingsSchema, version: u32, values: Settings) -> Migration {
    if version > schema.version {
        return Migration::Newer;
    }
    if version == schema.version {
        return Migration::Current {
            values,
            dropped: Vec::new(),
        };
    }
    let oldest = oldest_version(schema);
    if version < oldest {
        let dropped = values
            .iter()
            .map(|(field, value)| Dropped {
                field: field.into(),
                value: value.clone(),
                reason: DropReason::TooOld { oldest },
            })
            .collect();
        return Migration::Current {
            values: Settings::new(),
            dropped,
        };
    }
    let mut dropped = Vec::new();
    let stepped = schema
        .steps
        .iter()
        .filter(|step| step.to > version)
        .fold(values, |values, step| {
            apply_step(schema, step, &values, &mut dropped)
        });
    let values = drop_unfit(schema, &stepped, &mut dropped);
    Migration::Current { values, dropped }
}

/// The oldest settings version the schema migrates from: the one before its first step, or its
/// own version if it has no steps.
fn oldest_version(schema: &SettingsSchema) -> u32 {
    schema
        .steps
        .first()
        .map_or(schema.version, |step| step.to.saturating_sub(1))
}

fn apply_step(
    schema: &SettingsSchema,
    step: &Step,
    values: &Settings,
    dropped: &mut Vec<Dropped>,
) -> Settings {
    let renamed = rename(values, &step.renames);
    let transformed = step.transforms.iter().fold(renamed, |values, transform| {
        apply_transform(schema, transform, values, dropped)
    });
    step.resets.iter().fold(transformed, |values, name| {
        let (values, value) = take(&values, name);
        if let Some(value) = value {
            dropped.push(Dropped {
                field: name.clone(),
                value,
                reason: DropReason::Reset { step: step.to },
            });
        }
        values
    })
}

/// `values` with every renamed setting under its new name. The renames apply at once, so a
/// swap of two names works, and a renamed value replaces one already under the new name.
fn rename(values: &Settings, renames: &[Rename]) -> Settings {
    let (kept, moved): (Vec<_>, Vec<_>) = values
        .iter()
        .partition(|(name, _)| !renames.iter().any(|rename| rename.old == *name));
    let kept = kept
        .into_iter()
        .fold(Settings::new(), |settings, (name, value)| {
            settings.with(name, value.clone())
        });
    moved.into_iter().fold(kept, |settings, (name, value)| {
        renames
            .iter()
            .filter(|rename| rename.old == name)
            .fold(settings, |settings, rename| {
                settings.with(rename.new.as_str(), value.clone())
            })
    })
}

fn apply_transform(
    schema: &SettingsSchema,
    transform: &Transform,
    values: Settings,
    dropped: &mut Vec<Dropped>,
) -> Settings {
    match transform {
        Transform::ValueMap { field, pairs } => match values.get(field).and_then(|value| {
            pairs
                .iter()
                .find(|pair| pair.matches(value))
                .map(|pair| pair.new.clone())
        }) {
            Some(new) => values.with(field.as_str(), new),
            None => values,
        },
        Transform::LinearMap {
            field,
            multiply,
            offset,
            out_of_range,
        } => {
            let Some(old) = values.get(field).cloned() else {
                return values;
            };
            match linear_map(schema.field(field), &old, *multiply, *offset, *out_of_range) {
                Ok(new) => values.with(field.as_str(), new),
                Err(problem) => {
                    dropped.push(Dropped {
                        field: field.clone(),
                        value: old,
                        reason: DropReason::DoesNotFit(problem),
                    });
                    take(&values, field).0
                }
            }
        }
        Transform::Copy { field, from } => match values.get(from).cloned() {
            Some(value) => values.with(field.as_str(), value),
            None => values,
        },
    }
}

/// `value` multiplied by `multiply` with `offset` added, of the type `field` holds: an integer
/// field rounds it to the nearest whole number, halves up. A result outside the field's limits
/// moves to the nearest one, or is the problem it has if `out_of_range` resets it. A value that
/// isn't a number, or a field that isn't one, is left for the check after the steps.
fn linear_map(
    field: Option<&Field>,
    value: &Setting,
    multiply: f64,
    offset: f64,
    out_of_range: OutOfRange,
) -> Result<Setting, Problem> {
    let number = match value {
        Setting::Int(number) => int_to_f64(*number),
        Setting::F64(number) => *number,
        Setting::Bool(_) | Setting::Str(_) => return Ok(value.clone()),
    };
    let result = number * multiply + offset;
    match field.map(|field| &field.kind) {
        Some(FieldKind::Int { min, max, .. }) => {
            let problem = Problem::IntOutOfRange {
                min: *min,
                max: *max,
            };
            let nearest = match round_half_up(result) {
                Rounded::Int(rounded) if (*min..=*max).contains(&rounded) => {
                    return Ok(Setting::Int(rounded));
                }
                Rounded::Int(rounded) if rounded < *min => *min,
                Rounded::Below => *min,
                Rounded::Int(_) | Rounded::Above => *max,
                Rounded::NotANumber => return Err(problem),
            };
            match out_of_range {
                OutOfRange::Clamp => Ok(Setting::Int(nearest)),
                OutOfRange::Reset => Err(problem),
            }
        }
        Some(FieldKind::F64 { min, max, .. }) => {
            if (*min..=*max).contains(&result) {
                return Ok(Setting::F64(result));
            }
            match out_of_range {
                OutOfRange::Clamp if !result.is_nan() => Ok(Setting::F64(result.clamp(*min, *max))),
                OutOfRange::Clamp | OutOfRange::Reset => Err(Problem::F64OutOfRange {
                    min: *min,
                    max: *max,
                }),
            }
        }
        Some(
            FieldKind::Bool { .. }
            | FieldKind::Text { .. }
            | FieldKind::Choice { .. }
            | FieldKind::Colour { .. }
            | FieldKind::LineStyle { .. }
            | FieldKind::Column { .. },
        )
        | None => Ok(match value {
            Setting::Int(_) => match round_half_up(result) {
                Rounded::Int(rounded) => Setting::Int(rounded),
                Rounded::Above | Rounded::Below | Rounded::NotANumber => Setting::F64(result),
            },
            Setting::F64(_) | Setting::Bool(_) | Setting::Str(_) => Setting::F64(result),
        }),
    }
}

/// `values` with only the settings that fit `schema`, each other one in `dropped`.
fn drop_unfit(schema: &SettingsSchema, values: &Settings, dropped: &mut Vec<Dropped>) -> Settings {
    values.iter().fold(Settings::new(), |kept, (name, value)| {
        let problem = schema
            .field(name)
            .map_or(Err(Problem::Unknown), |field| field.check(Some(value)));
        match problem {
            Ok(()) => kept.with(name, value.clone()),
            Err(problem) => {
                dropped.push(Dropped {
                    field: name.into(),
                    value: value.clone(),
                    reason: DropReason::DoesNotFit(problem),
                });
                kept
            }
        }
    })
}

/// `values` without `name`, and the value it had.
fn take(values: &Settings, name: &str) -> (Settings, Option<Setting>) {
    let taken = values.get(name).cloned();
    let rest = values
        .iter()
        .filter(|(other, _)| *other != name)
        .fold(Settings::new(), |rest, (other, value)| {
            rest.with(other, value.clone())
        });
    (rest, taken)
}

/// A number rounded to a whole one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rounded {
    /// It fits in an `i64`.
    Int(i64),
    /// It is below `i64::MIN`.
    Below,
    /// It is above `i64::MAX`.
    Above,
    /// It is a NaN.
    NotANumber,
}

/// 2^52, from which every `f64` is a whole number.
const TWO_TO_52: f64 = 4_503_599_627_370_496.0;

/// 2^63, the first `f64` above `i64::MAX`. `-2^63` is `i64::MIN`.
const TWO_TO_63: f64 = TWO_TO_52 * 2048.0;

/// `value` rounded to the nearest whole number, halves up, as ADR 0060 rounds. `core` has no
/// `floor`, and the crate takes no `libm`, so it floors by truncating.
fn round_half_up(value: f64) -> Rounded {
    if value.is_nan() {
        return Rounded::NotANumber;
    }
    let floor = floor(value);
    // `value - floor` is exact, so a value just below a half isn't rounded up as
    // `floor(value + 0.5)` would.
    let rounded = if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    };
    if rounded < -TWO_TO_63 {
        Rounded::Below
    } else if rounded >= TWO_TO_63 {
        Rounded::Above
    } else {
        Rounded::Int(whole_to_int(rounded))
    }
}

/// The largest whole number at most `value`, which isn't a NaN.
fn floor(value: f64) -> f64 {
    if value.abs() >= TWO_TO_52 {
        return value;
    }
    let truncated = int_to_f64(whole_to_int(value));
    if truncated > value {
        truncated - 1.0
    } else {
        truncated
    }
}

/// `value` truncated to an `i64`. The callers pass a value from `-2^63` to below `2^63`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the callers pass a value that fits, and truncating is the point"
)]
const fn whole_to_int(value: f64) -> i64 {
    value as i64
}

/// `value` as an `f64`, the nearest one past 2^53.
#[expect(
    clippy::cast_precision_loss,
    reason = "a linear map of an integer past 2^53 works on the nearest f64"
)]
const fn int_to_f64(value: i64) -> f64 {
    value as f64
}

#[cfg(test)]
mod tests;
