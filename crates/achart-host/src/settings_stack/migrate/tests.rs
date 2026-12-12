use achart_abi::settings_schema::{
    OutOfRange, Problem, Rename, StaticChoice, StaticField, StaticGroup, StaticSettingsSchema,
    Step, Transform, ValuePair,
};
use achart_abi::{Setting, Settings, SettingsSchema};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{
    DropReason, Dropped, Migration, Rounded, TWO_TO_52, TWO_TO_63, migrate, round_half_up,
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
    let (values, _) = current(migrate(&macd(), 1, values));
    assert_eq!(values.get("fast"), Some(&Setting::Int(9)));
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
    // -2.5 rounds up to -2, which is below the minimum, so it clamps to 1.
    for (period, fast) in [(5, 3), (4, 2), (7, 4), (-5, 1)] {
        let half = linear("fast", 0.5, 0.0, OutOfRange::Clamp);
        let (values, _) = map_one(half, Settings::new().with("fast", i64::from(period)));
        assert_eq!(values.get("fast"), Some(&Setting::Int(fast)), "{period}");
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
        let map = linear("width", 1.0, 0.0, out_of_range);
        let (values, drops) = map_one(map, Settings::new().with("width", f64::NAN));
        assert_eq!(values, Settings::new());
        let problem = Problem::F64OutOfRange {
            min: 0.0,
            max: 10.0,
        };
        let reasons: Vec<_> = drops.into_iter().map(|drop| drop.reason).collect();
        assert_eq!(reasons, vec![DropReason::DoesNotFit(problem)]);
        let map = linear("fast", 1.0, 0.0, out_of_range);
        let (values, drops) = map_one(map, Settings::new().with("fast", f64::NAN));
        assert_eq!(values, Settings::new());
        // A NaN isn't equal to itself, so only the reasons compare.
        let reasons: Vec<_> = drops.into_iter().map(|drop| drop.reason).collect();
        assert_eq!(reasons, vec![DropReason::DoesNotFit(FAST_RANGE)]);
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
