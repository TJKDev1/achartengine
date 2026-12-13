extern crate std;

use achart_abi::settings_schema::ToSchema;
use achart_abi::settings_schema::{
    FieldKind, MAX_FIELDS, MAX_STEPS, OutOfRange, Problem, Rename, StaticChoice, StaticField,
    StaticGroup, StaticSettingsSchema, Step, Transform, ValuePair,
};
use achart_abi::{Setting, Settings, SettingsCodec, SettingsSchema};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::settings_stack::MAX_LAYER_BYTES;

use super::{
    DropReason, Dropped, Migration, Rounded, TWO_TO_52, TWO_TO_63, floor, migrate, round_half_up,
};

const MACD: StaticSettingsSchema = StaticSettingsSchema {
    groups: &[StaticGroup {
        label: "Inputs",
        fields: &[
            StaticField::int("fast", "Fast", 12, 1..=500, 1),
            StaticField::int("slow", "Slow", 26, 1..=500, 1),
            StaticField::choice(
                "bands",
                "Bands",
                "none",
                &[
                    StaticChoice {
                        value: "none",
                        label: "None",
                    },
                    StaticChoice {
                        value: "bands",
                        label: "Bands",
                    },
                ],
            ),
            StaticField::f64("width", "Width", 2.0, 0.0..=10.0, 0.5),
            StaticField::colour("colour", "Colour", "#2962ff"),
            StaticField::int("shift", "Shift", 0, -50..=50, 1),
        ],
    }],
};

fn rename(old: &str, new: &str) -> Rename {
    Rename {
        old: old.into(),
        new: new.into(),
    }
}

fn linear(field: &str, multiply: f64, offset: f64, out_of_range: OutOfRange) -> Transform {
    Transform::LinearMap {
        field: field.into(),
        multiply,
        offset,
        out_of_range,
    }
}

/// Version 3 of MACD's settings. Version 2 renamed `period` to `fast`, copied it to `slow` and
/// made the bool `show_bands` the choice `bands`; version 3 doubled `width` and reset `colour`.
fn macd() -> SettingsSchema {
    SettingsSchema {
        version: 3,
        steps: vec![
            Step {
                to: 2,
                renames: vec![rename("period", "fast"), rename("show_bands", "bands")],
                transforms: vec![
                    Transform::Copy {
                        field: "slow".into(),
                        from: "fast".into(),
                    },
                    Transform::ValueMap {
                        field: "bands".into(),
                        pairs: vec![
                            ValuePair {
                                old: Setting::Bool(true),
                                new: Setting::Str("bands".into()),
                            },
                            ValuePair {
                                old: Setting::Bool(false),
                                new: Setting::Str("none".into()),
                            },
                        ],
                    },
                ],
                resets: Vec::new(),
            },
            Step {
                to: 3,
                renames: Vec::new(),
                transforms: vec![linear("width", 2.0, 0.0, OutOfRange::Clamp)],
                resets: vec!["colour".into()],
            },
        ],
        ..MACD.to_schema()
    }
}

/// MACD's settings at version 2, with one step, to 2, that applies `transform`.
fn one_step(transform: Transform) -> SettingsSchema {
    SettingsSchema {
        version: 2,
        steps: vec![Step {
            to: 2,
            renames: Vec::new(),
            transforms: vec![transform],
            resets: Vec::new(),
        }],
        ..MACD.to_schema()
    }
}

/// Migrates `values` from version 1 with the one step of [`one_step`].
fn map_one(transform: Transform, values: Settings) -> (Settings, Vec<Dropped>) {
    current(migrate(&one_step(transform), 1, values))
}

fn current(migration: Migration) -> (Settings, Vec<Dropped>) {
    match migration {
        Migration::Current { values, dropped } => (values, dropped),
        Migration::Newer => panic!("the layer is newer"),
    }
}

fn dropped(field: &str, value: impl Into<Setting>, reason: DropReason) -> Dropped {
    Dropped {
        field: String::from(field),
        value: value.into(),
        reason,
    }
}

/// One integer setting from 1 to 10.
const PERIOD: StaticSettingsSchema = StaticSettingsSchema {
    groups: &[StaticGroup {
        label: "Inputs",
        fields: &[StaticField::int("period", "Period", 5, 1..=10, 1)],
    }],
};

const FAST_RANGE: Problem = Problem::IntOutOfRange { min: 1, max: 500 };

#[test]
fn values_of_the_schemas_version_come_back_as_they_were() {
    let values = Settings::new().with("fast", 0_i64).with("gone", true);
    assert_eq!(
        migrate(&macd(), 3, values.clone()),
        Migration::Current {
            values,
            dropped: Vec::new()
        }
    );
}

#[test]
fn values_of_a_newer_version_arent_migrated() {
    let values = Settings::new().with("fast", 9_i64);
    assert_eq!(migrate(&macd(), 4, values), Migration::Newer);
}

#[test]
fn each_step_applies_its_renames_then_transforms_then_resets() {
    let values = Settings::new()
        .with("period", 20_i64)
        .with("show_bands", true)
        .with("width", 3.0)
        .with("colour", "#ff0000");
    let (values, drops) = current(migrate(&macd(), 1, values));
    assert_eq!(
        values,
        Settings::new()
            .with("fast", 20_i64)
            .with("slow", 20_i64)
            .with("bands", "bands")
            .with("width", 6.0)
    );
    assert_eq!(
        drops,
        vec![dropped("colour", "#ff0000", DropReason::Reset { step: 3 })]
    );
}

#[test]
fn a_migration_starts_at_the_step_after_the_layers_version() {
    // From version 2, the renames of the step to 2 don't apply, so `period` is unknown.
    let values = Settings::new().with("period", 20_i64).with("width", 3.0);
    let (values, drops) = current(migrate(&macd(), 2, values));
    assert_eq!(values, Settings::new().with("width", 6.0));
    assert_eq!(
        drops,
        vec![dropped(
            "period",
            20_i64,
            DropReason::DoesNotFit(Problem::Unknown)
        )]
    );
}

#[test]
fn a_migration_drops_what_doesnt_fit_after_the_steps() {
    let values = Settings::new()
        .with("period", 900_i64)
        .with("show_bands", "maybe");
    let (values, drops) = current(migrate(&macd(), 1, values));
    assert_eq!(values, Settings::new());
    let too_large = DropReason::DoesNotFit(FAST_RANGE);
    assert_eq!(
        drops,
        vec![
            dropped(
                "bands",
                "maybe",
                DropReason::DoesNotFit(Problem::NotAnOption)
            ),
            dropped("fast", 900_i64, too_large.clone()),
            dropped("slow", 900_i64, too_large),
        ]
    );
}

#[test]
fn a_layer_older_than_the_oldest_step_resets_entirely() {
    let values = Settings::new().with("fast", 9_i64).with("width", 1.0);
    let (values, drops) = current(migrate(&macd(), 0, values));
    assert_eq!(values, Settings::new());
    let too_old = DropReason::TooOld { oldest: 1 };
    assert_eq!(
        drops,
        vec![
            dropped("fast", 9_i64, too_old.clone()),
            dropped("width", 1.0, too_old),
        ]
    );
}

#[test]
fn without_steps_any_older_layer_resets() {
    let schema = SettingsSchema {
        version: 2,
        ..MACD.to_schema()
    };
    let (values, drops) = current(migrate(&schema, 1, Settings::new().with("fast", 9_i64)));
    assert_eq!(values, Settings::new());
    assert_eq!(
        drops,
        vec![dropped("fast", 9_i64, DropReason::TooOld { oldest: 2 })]
    );
}

#[test]
fn renames_apply_at_once() {
    let schema = SettingsSchema {
        version: 2,
        steps: vec![Step {
            to: 2,
            renames: vec![rename("fast", "slow"), rename("slow", "fast")],
            transforms: Vec::new(),
            resets: Vec::new(),
        }],
        ..MACD.to_schema()
    };
    let values = Settings::new().with("fast", 9_i64).with("slow", 30_i64);
    let (values, _) = current(migrate(&schema, 1, values));
    assert_eq!(
        values,
        Settings::new().with("fast", 30_i64).with("slow", 9_i64)
    );
}

#[test]
fn a_renamed_value_replaces_the_one_under_its_new_name() {
    let values = Settings::new().with("period", 9_i64).with("fast", 30_i64);
    let (values, drops) = current(migrate(&macd(), 1, values));
    assert_eq!(values.get("fast"), Some(&Setting::Int(9)));
    assert_eq!(
        drops,
        vec![dropped("fast", 30_i64, DropReason::Replaced { step: 2 })]
    );
}

#[test]
fn two_renames_to_one_name_keep_the_last_and_report_the_first() {
    // The decoder refuses such a step, but a schema built in code can have one.
    let schema = SettingsSchema {
        version: 2,
        steps: vec![Step {
            to: 2,
            renames: vec![rename("a", "fast"), rename("b", "fast")],
            transforms: Vec::new(),
            resets: Vec::new(),
        }],
        ..MACD.to_schema()
    };
    let values = Settings::new().with("a", 9_i64).with("b", 30_i64);
    let (values, drops) = current(migrate(&schema, 1, values));
    assert_eq!(values, Settings::new().with("fast", 30_i64));
    assert_eq!(
        drops,
        vec![dropped("fast", 9_i64, DropReason::Replaced { step: 2 })]
    );
}

#[test]
fn a_linear_map_takes_the_limits_of_the_field_a_later_step_renames_it_to() {
    let schema = SettingsSchema {
        version: 3,
        steps: vec![
            Step {
                to: 2,
                renames: Vec::new(),
                transforms: vec![linear("len", 100.0, 0.0, OutOfRange::Clamp)],
                resets: Vec::new(),
            },
            Step {
                to: 3,
                renames: vec![rename("len", "period")],
                transforms: Vec::new(),
                resets: Vec::new(),
            },
        ],
        ..PERIOD.to_schema()
    };
    let (values, drops) = current(migrate(&schema, 1, Settings::new().with("len", 5_i64)));
    assert_eq!(values, Settings::new().with("period", 10_i64));
    assert_eq!(drops, Vec::new());
}

#[test]
fn a_linear_map_follows_renames_through_several_steps() {
    // `a` becomes `b` and then `fast`, and the map in the first step clamps to `fast`'s limits.
    // `fast` is renamed in the first step too, which mustn't change what `a` ends up as.
    let schema = SettingsSchema {
        version: 4,
        steps: vec![
            Step {
                to: 2,
                renames: vec![rename("fast", "old_fast")],
                transforms: vec![linear("a", 1000.0, 0.0, OutOfRange::Clamp)],
                resets: Vec::new(),
            },
            Step {
                to: 3,
                renames: vec![rename("a", "b")],
                transforms: Vec::new(),
                resets: Vec::new(),
            },
            Step {
                to: 4,
                renames: vec![rename("b", "fast")],
                transforms: Vec::new(),
                resets: Vec::new(),
            },
        ],
        ..MACD.to_schema()
    };
    let (values, _) = current(migrate(&schema, 1, Settings::new().with("a", 9_i64)));
    assert_eq!(values, Settings::new().with("fast", 500_i64));
    // From version 3, only the last rename applies, and `b` isn't mapped.
    let (values, _) = current(migrate(&schema, 3, Settings::new().with("b", 9_i64)));
    assert_eq!(values, Settings::new().with("fast", 9_i64));
}

#[test]
fn a_value_map_leaves_a_value_it_doesnt_list() {
    let map = Transform::ValueMap {
        field: "bands".into(),
        pairs: vec![ValuePair {
            old: Setting::Str("old".into()),
            new: Setting::Str("none".into()),
        }],
    };
    let (values, _) = map_one(map, Settings::new().with("bands", "bands"));
    assert_eq!(values, Settings::new().with("bands", "bands"));
}

#[test]
fn a_value_map_matches_as_value_pair_matches() {
    // `matches` takes a NaN for a NaN, which `==` doesn't.
    let map = Transform::ValueMap {
        field: "width".into(),
        pairs: vec![ValuePair {
            old: Setting::F64(f64::NAN),
            new: Setting::F64(1.0),
        }],
    };
    let (values, drops) = map_one(map, Settings::new().with("width", f64::NAN));
    assert_eq!(values, Settings::new().with("width", 1.0));
    assert_eq!(drops, Vec::new());
}

#[test]
fn a_copy_without_its_source_leaves_the_setting() {
    let copy = Transform::Copy {
        field: "slow".into(),
        from: "fast".into(),
    };
    let (values, _) = map_one(copy, Settings::new().with("slow", 30_i64));
    assert_eq!(values, Settings::new().with("slow", 30_i64));
}

#[test]
fn a_linear_map_rounds_an_integer_halves_up() {
    for (shift, halved) in [(5, 3), (4, 2), (7, 4), (-5, -2), (-7, -3), (-1, 0)] {
        let half = linear("shift", 0.5, 0.0, OutOfRange::Clamp);
        let (values, _) = map_one(half, Settings::new().with("shift", i64::from(shift)));
        assert_eq!(values.get("shift"), Some(&Setting::Int(halved)), "{shift}");
    }
}

#[test]
fn a_linear_map_clamps_to_the_fields_limits() {
    for (multiply, fast, clamped) in [
        (100.0, 9, 500),
        (100.0, -9, 1),
        (100.0, 0, 1),
        (1e300, 9, 500),
        (1e300, -9, 1),
    ] {
        let map = linear("fast", multiply, 0.0, OutOfRange::Clamp);
        let (values, drops) = map_one(map, Settings::new().with("fast", i64::from(fast)));
        assert_eq!(values.get("fast"), Some(&Setting::Int(clamped)), "{fast}");
        assert_eq!(drops, Vec::new());
    }
}

#[test]
fn a_linear_map_that_resets_drops_a_result_outside_the_limits() {
    let map = linear("fast", 100.0, 0.0, OutOfRange::Reset);
    let values = Settings::new().with("fast", 9_i64).with("slow", 9_i64);
    let (values, drops) = map_one(map, values);
    assert_eq!(values, Settings::new().with("slow", 9_i64));
    assert_eq!(
        drops,
        vec![dropped("fast", 9_i64, DropReason::DoesNotFit(FAST_RANGE))]
    );
}

#[test]
fn a_linear_map_that_resets_keeps_a_result_inside_the_limits() {
    let map = linear("fast", 2.0, 1.0, OutOfRange::Reset);
    let (values, _) = map_one(map, Settings::new().with("fast", 9_i64));
    assert_eq!(values, Settings::new().with("fast", 19_i64));
}

#[test]
fn a_linear_map_of_an_f64_clamps_or_resets() {
    let clamp = || linear("width", 3.0, 0.0, OutOfRange::Clamp);
    let (values, _) = map_one(clamp(), Settings::new().with("width", 4.0));
    assert_eq!(values, Settings::new().with("width", 10.0));
    let (values, _) = map_one(clamp(), Settings::new().with("width", -4.0));
    assert_eq!(values, Settings::new().with("width", 0.0));
    let reset = linear("width", 3.0, 0.0, OutOfRange::Reset);
    let (values, drops) = map_one(reset, Settings::new().with("width", 4.0));
    assert_eq!(values, Settings::new());
    let problem = Problem::F64OutOfRange {
        min: 0.0,
        max: 10.0,
    };
    assert_eq!(
        drops,
        vec![dropped("width", 4.0, DropReason::DoesNotFit(problem))]
    );
}

#[test]
fn a_linear_map_gives_the_type_of_a_number_field() {
    let map = linear("width", 0.5, 0.0, OutOfRange::Clamp);
    let (values, _) = map_one(map, Settings::new().with("width", 3_i64));
    assert_eq!(values, Settings::new().with("width", 1.5));
    let map = linear("fast", 1.0, 0.0, OutOfRange::Clamp);
    let (values, _) = map_one(map, Settings::new().with("fast", 2.5));
    assert_eq!(values, Settings::new().with("fast", 3_i64));
}

#[test]
fn a_linear_map_drops_a_nan() {
    for out_of_range in [OutOfRange::Clamp, OutOfRange::Reset] {
        // Infinity times 0 is a NaN, which fits no range, and the drop has the value before.
        let map = linear("width", 0.0, 0.0, out_of_range);
        let (values, drops) = map_one(map, Settings::new().with("width", f64::INFINITY));
        assert_eq!(values, Settings::new());
        let problem = Problem::F64OutOfRange {
            min: 0.0,
            max: 10.0,
        };
        assert_eq!(
            drops,
            vec![dropped(
                "width",
                f64::INFINITY,
                DropReason::DoesNotFit(problem)
            )]
        );
        let map = linear("fast", 0.0, 0.0, out_of_range);
        let (values, drops) = map_one(map, Settings::new().with("fast", f64::NEG_INFINITY));
        assert_eq!(values, Settings::new());
        assert_eq!(
            drops,
            vec![dropped(
                "fast",
                f64::NEG_INFINITY,
                DropReason::DoesNotFit(FAST_RANGE)
            )]
        );
    }
}

#[test]
fn a_linear_map_leaves_a_value_that_isnt_a_number() {
    let map = linear("fast", 2.0, 0.0, OutOfRange::Clamp);
    let (_, drops) = map_one(map, Settings::new().with("fast", "nine"));
    let problem = Problem::WrongType {
        expected: "an integer",
    };
    assert_eq!(
        drops,
        vec![dropped("fast", "nine", DropReason::DoesNotFit(problem))]
    );
}

#[test]
fn a_linear_map_of_a_field_that_isnt_a_number_keeps_the_values_type() {
    // The check after the steps drops each mapped value, which the report shows.
    for (field, multiply, value, mapped) in [
        ("gone", 0.5, Setting::Int(5), Setting::Int(3)),
        ("gone", 0.5, Setting::F64(5.0), Setting::F64(2.5)),
        ("gone", 1e300, Setting::Int(5), Setting::F64(5e300)),
        ("colour", 2.0, Setting::Int(5), Setting::Int(10)),
    ] {
        let map = linear(field, multiply, 0.0, OutOfRange::Clamp);
        let (_, drops) = map_one(map, Settings::new().with(field, value));
        assert_eq!(
            drops.first().map(|drop| &drop.value),
            Some(&mapped),
            "{field}"
        );
    }
}

#[test]
fn rounding_takes_halves_up() {
    assert_eq!(round_half_up(2.5), Rounded::Int(3));
    assert_eq!(round_half_up(2.4), Rounded::Int(2));
    assert_eq!(round_half_up(-2.5), Rounded::Int(-2));
    assert_eq!(round_half_up(-0.5), Rounded::Int(0));
    assert_eq!(round_half_up(-0.0), Rounded::Int(0));
    assert_eq!(round_half_up(-0.6), Rounded::Int(-1));
    assert_eq!(round_half_up(-3.0), Rounded::Int(-3));
    // Just below a half, which `floor(value + 0.5)` would round up.
    assert_eq!(round_half_up(0.499_999_999_999_999_94), Rounded::Int(0));
    assert_eq!(round_half_up(TWO_TO_52 - 0.5), Rounded::Int(1 << 52));
    assert_eq!(
        round_half_up(-TWO_TO_52 - 2.0),
        Rounded::Int(-(1 << 52) - 2)
    );
}

#[test]
fn rounding_reports_what_doesnt_fit_an_integer() {
    assert_eq!(round_half_up(f64::NAN), Rounded::NotANumber);
    assert_eq!(round_half_up(TWO_TO_63), Rounded::Above);
    assert_eq!(round_half_up(f64::INFINITY), Rounded::Above);
    assert_eq!(round_half_up(-TWO_TO_63), Rounded::Int(i64::MIN));
    assert_eq!(round_half_up(-TWO_TO_63 * 2.0), Rounded::Below);
    assert_eq!(round_half_up(f64::NEG_INFINITY), Rounded::Below);
}

#[test]
fn a_linear_map_clamps_to_limits_in_the_wrong_order_without_panicking() {
    // The decoder refuses such limits, but a schema built in code can have them.
    let mut schema = one_step(linear("width", 1.0, 0.0, OutOfRange::Clamp));
    for field in schema.groups.iter_mut().flat_map(|group| &mut group.fields) {
        if let FieldKind::F64 { min, max, .. } = &mut field.kind {
            (*min, *max) = (10.0, f64::NAN);
        }
    }
    let (_, drops) = current(migrate(&schema, 1, Settings::new().with("width", 3.0)));
    assert_eq!(
        drops.len(),
        1,
        "3 is outside, and 10 doesn't fit a NaN maximum either"
    );
}

/// As many names as a step may change, `prefix` and a number.
fn names(prefix: &'static str) -> impl Iterator<Item = String> {
    (0..MAX_FIELDS).map(move |index| format!("{prefix}{index}"))
}

/// How many settings fit in a full layer: the map's length takes 3 bytes, and each setting 7,
/// a name of `n` and 4 digits after a byte of length, and a value of one byte.
const FULL_LAYER: usize = (MAX_LAYER_BYTES - 3) / 7;

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "a coarse bound on wall time catches work that grows with values times steps"
)]
fn migration_work_grows_with_the_values_not_with_values_times_steps() {
    // A full layer of names the schema doesn't have, through as many steps as the decoder
    // allows, each with as many renames, transforms and resets as it allows. A migration that
    // touched every value for each change took minutes on this; one that looks each change up
    // by name takes milliseconds, so a bound of seconds holds on a slow machine.
    let step = |to: u32| Step {
        to,
        renames: names("r")
            .zip(names("s"))
            .map(|(old, new)| Rename { old, new })
            .collect(),
        transforms: names("t")
            .map(|field| Transform::LinearMap {
                field,
                multiply: 2.0,
                offset: 1.0,
                out_of_range: OutOfRange::Clamp,
            })
            .collect(),
        resets: names("u").collect(),
    };
    let last = u32::try_from(MAX_STEPS).unwrap() + 1;
    let schema = SettingsSchema {
        version: last,
        steps: (2..=last).map(step).collect(),
        ..MACD.to_schema()
    };
    let values = (0..FULL_LAYER).fold(Settings::new(), |values, index| {
        values.with(format!("n{index:04}"), 1_i64)
    });
    assert!(values.encode().unwrap().len() <= MAX_LAYER_BYTES);
    let started = std::time::Instant::now();
    let (_, drops) = current(migrate(&schema, 1, values));
    let took = started.elapsed();
    assert_eq!(drops.len(), FULL_LAYER);
    assert!(took.as_secs() < 5, "{took:?}");
}

#[test]
fn floor_keeps_a_whole_number() {
    for value in [-3.0, -1.0, 0.0, 2.0, TWO_TO_52 - 1.0, TWO_TO_52, -TWO_TO_52] {
        assert_eq!(floor(value).to_bits(), value.to_bits(), "{value}");
    }
    assert_eq!(floor(-2.5).to_bits(), (-3.0_f64).to_bits());
    assert_eq!(floor(2.5).to_bits(), 2.0_f64.to_bits());
}

#[test]
fn a_linear_map_keeps_a_result_on_a_limit() {
    for (multiply, fast) in [(1.0, 500), (0.002, 1)] {
        let map = linear("fast", multiply, 0.0, OutOfRange::Reset);
        let (values, drops) = map_one(map, Settings::new().with("fast", 500_i64));
        assert_eq!(
            values,
            Settings::new().with("fast", i64::from(fast)),
            "{multiply}"
        );
        assert_eq!(drops, Vec::new());
    }
}
