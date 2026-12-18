//! Migrates a layer's values from the settings version they were written for to the schema's,
//! with the steps the schema declares (ADR 0062).

use achart_abi::settings_schema::{Field, FieldKind, OutOfRange, Problem, Step, Transform};
use achart_abi::{Setting, Settings, SettingsSchema};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// What migrating a layer's values gives.
#[derive(Clone, Debug, PartialEq)]
pub enum Migration {
    /// The values migrated to the schema's settings version, and the values dropped on the way.
    /// Values written for the schema's version come back as they were, unfit ones too.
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
    /// The step to settings version `step` renamed another setting to this one's name, and
    /// the renamed value took its place.
    Replaced {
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

/// The values while a migration works on them, by name.
type Values = BTreeMap<String, Setting>;

/// Migrates `values`, written for settings `version`, to `schema`'s version.
///
/// A layer older than the oldest step resets entirely. Otherwise each step from `version` on
/// applies its renames, its transforms in order and its resets, and then every value that
/// doesn't fit the schema is dropped.
///
/// Each rename, transform and reset is a lookup by name, so the work grows with the values
/// times the logarithm of their count, plus the schema's steps and fields, which
/// [`SettingsSchema::decode`] limits: never with the values times the steps.
#[must_use]
pub fn migrate(schema: &SettingsSchema, version: u32, values: Settings) -> Migration {
    migrate_for(schema, version, values, None)
}

/// As [`migrate`], accepting `plugin`'s own tokens `{plugin/<plugin>/<token>}` in colour and
/// line-style fields when `plugin` is `Some`.
#[must_use]
pub fn migrate_for(
    schema: &SettingsSchema,
    version: u32,
    values: Settings,
    plugin: Option<&str>,
) -> Migration {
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
    let fields: BTreeMap<&str, &Field> = schema
        .fields()
        .map(|field| (field.name.as_str(), field))
        .collect();
    let mut values: Values = values
        .iter()
        .map(|(name, value)| (String::from(name), value.clone()))
        .collect();
    let mut dropped = Vec::new();
    for (step, names) in schema.steps.iter().zip(current_names(&schema.steps)) {
        if step.to > version {
            let current_field = |name: &str| {
                let current = names.get(name).copied().unwrap_or(name);
                fields.get(current).copied()
            };
            apply_step(step, current_field, &mut values, &mut dropped);
        }
    }
    let values = drop_unfit(&fields, values, &mut dropped, plugin);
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

/// For each step, the name in the schema's version of each setting its linear maps change,
/// where a later step renamed it. A linear map takes the limits of the field it ends up as.
///
/// It goes from the last step back, keeping what each name after a step is called in the
/// schema's version, so each rename and linear map is one lookup.
fn current_names(steps: &[Step]) -> Vec<BTreeMap<&str, &str>> {
    let mut later: BTreeMap<&str, &str> = BTreeMap::new();
    let mut names: Vec<BTreeMap<&str, &str>> = steps
        .iter()
        .rev()
        .map(|step| {
            let mapped: BTreeMap<&str, &str> = step
                .transforms
                .iter()
                .filter_map(|transform| match transform {
                    Transform::LinearMap { field, .. } => later
                        .get(field.as_str())
                        .map(|current| (field.as_str(), *current)),
                    Transform::ValueMap { .. } | Transform::Copy { .. } => None,
                })
                .collect();
            // Before this step, a renamed setting goes by its old name. The renames apply at
            // once, so every lookup comes before any change.
            let before: Vec<(&str, &str)> = step
                .renames
                .iter()
                .map(|rename| {
                    let new = rename.new.as_str();
                    (rename.old.as_str(), later.get(new).copied().unwrap_or(new))
                })
                .collect();
            later.extend(before);
            mapped
        })
        .collect();
    names.reverse();
    names
}

fn apply_step<'s>(
    step: &Step,
    current_field: impl Fn(&str) -> Option<&'s Field>,
    values: &mut Values,
    dropped: &mut Vec<Dropped>,
) {
    rename(step, values, dropped);
    for transform in &step.transforms {
        apply_transform(transform, &current_field, values, dropped);
    }
    for name in &step.resets {
        if let Some(value) = values.remove(name) {
            dropped.push(Dropped {
                field: name.clone(),
                value,
                reason: DropReason::Reset { step: step.to },
            });
        }
    }
}

/// Moves every renamed setting to its new name. The renames apply at once, so a swap of two
/// names works. A renamed value replaces one already under the new name, which is dropped.
fn rename(step: &Step, values: &mut Values, dropped: &mut Vec<Dropped>) {
    let moved: Vec<(&str, Setting)> = step
        .renames
        .iter()
        .filter_map(|rename| Some((rename.new.as_str(), values.remove(&rename.old)?)))
        .collect();
    for (new, value) in moved {
        if let Some(replaced) = values.insert(new.into(), value) {
            dropped.push(Dropped {
                field: new.into(),
                value: replaced,
                reason: DropReason::Replaced { step: step.to },
            });
        }
    }
}

fn apply_transform<'s>(
    transform: &Transform,
    current_field: impl Fn(&str) -> Option<&'s Field>,
    values: &mut Values,
    dropped: &mut Vec<Dropped>,
) {
    match transform {
        Transform::ValueMap { field, pairs } => {
            if let Some(value) = values.get_mut(field)
                && let Some(pair) = pairs.iter().find(|pair| pair.matches(value))
            {
                *value = pair.new.clone();
            }
        }
        Transform::LinearMap {
            field,
            multiply,
            offset,
            out_of_range,
        } => {
            let Some(value) = values.get_mut(field) else {
                return;
            };
            match linear_map(
                current_field(field),
                value,
                *multiply,
                *offset,
                *out_of_range,
            ) {
                Ok(new) => *value = new,
                Err(problem) => {
                    if let Some(old) = values.remove(field) {
                        dropped.push(Dropped {
                            field: field.clone(),
                            value: old,
                            reason: DropReason::DoesNotFit(problem),
                        });
                    }
                }
            }
        }
        Transform::Copy { field, from } => {
            if let Some(value) = values.get(from).cloned() {
                values.insert(field.clone(), value);
            }
        }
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
            // The nearest whole number inside the limits, and whether the result was already.
            let (nearest, inside) = match round_half_up(result) {
                Rounded::Int(rounded) => {
                    let nearest = rounded.max(*min).min(*max);
                    (nearest, nearest == rounded)
                }
                Rounded::Below => (*min, false),
                Rounded::Above => (*max, false),
                Rounded::NotANumber => return Err(problem),
            };
            match (inside, out_of_range) {
                (true, OutOfRange::Clamp | OutOfRange::Reset) | (false, OutOfRange::Clamp) => {
                    Ok(Setting::Int(nearest))
                }
                (false, OutOfRange::Reset) => Err(problem),
            }
        }
        Some(FieldKind::F64 { min, max, .. }) => {
            if (*min..=*max).contains(&result) {
                return Ok(Setting::F64(result));
            }
            match out_of_range {
                OutOfRange::Clamp if !result.is_nan() => {
                    Ok(Setting::F64(result.max(*min).min(*max)))
                }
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

/// The values that fit their fields, each other one in `dropped`.
fn drop_unfit(
    fields: &BTreeMap<&str, &Field>,
    values: Values,
    dropped: &mut Vec<Dropped>,
    plugin: Option<&str>,
) -> Settings {
    values
        .into_iter()
        .fold(Settings::new(), |kept, (name, value)| {
            let fits = fields
                .get(name.as_str())
                .map_or(Err(Problem::Unknown), |field| {
                    field.check_for(Some(&value), plugin)
                });
            match fits {
                Ok(()) => kept.with(name, value),
                Err(problem) => {
                    dropped.push(Dropped {
                        field: name,
                        value,
                        reason: DropReason::DoesNotFit(problem),
                    });
                    kept
                }
            }
        })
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
