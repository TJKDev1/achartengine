use super::{
    NANOS_PER_SECOND as SECOND, OffsetChange, Stretch, ZoneError, ZoneOffsets, local_day_and_time,
};
use achart_core::Timestamp;
use achart_core::calendar::NANOS_PER_DAY;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;

fn change(seconds: i64, offset_seconds: i32) -> OffsetChange {
    OffsetChange {
        at: Timestamp(seconds * SECOND),
        offset_seconds,
    }
}

/// A zone at `initial` seconds that changes to each offset at each time, both in seconds.
fn zone(initial: i32, changes: &[(i64, i32)]) -> ZoneOffsets {
    let changes = changes
        .iter()
        .map(|&(seconds, offset)| change(seconds, offset))
        .collect();
    ZoneOffsets::new(initial, changes).unwrap()
}

fn stretch(first: i64, last: i64, offset_seconds: i32) -> Stretch {
    Stretch {
        first: Timestamp(first),
        last: Timestamp(last),
        offset_seconds,
    }
}

#[test]
fn offsets_must_be_under_a_day() {
    let cases = [
        (86_399, Ok(())),
        (-86_399, Ok(())),
        (86_400, Err(ZoneError::OffsetOutOfRange)),
        (-86_400, Err(ZoneError::OffsetOutOfRange)),
        (i32::MIN, Err(ZoneError::OffsetOutOfRange)),
    ];
    for (offset, expected) in cases {
        assert_eq!(
            ZoneOffsets::fixed(offset).map(|_| ()),
            expected,
            "initial offset {offset}"
        );
        assert_eq!(
            ZoneOffsets::new(0, vec![change(0, offset)]).map(|_| ()),
            expected,
            "changed offset {offset}"
        );
    }
}

#[test]
fn changes_must_ascend() {
    let cases = [
        (vec![change(1, 0), change(2, 0)], Ok(())),
        (
            vec![change(1, 0), change(1, 0)],
            Err(ZoneError::ChangesOutOfOrder),
        ),
        (
            vec![change(2, 0), change(1, 0)],
            Err(ZoneError::ChangesOutOfOrder),
        ),
        (
            vec![change(1, 0), change(3, 0), change(2, 0)],
            Err(ZoneError::ChangesOutOfOrder),
        ),
    ];
    for (changes, expected) in cases {
        let at: Vec<i64> = changes.iter().map(|change| change.at.0).collect();
        assert_eq!(
            ZoneOffsets::new(0, changes).map(|_| ()),
            expected,
            "changes at {at:?}"
        );
    }
}

#[test]
fn errors_explain_themselves() {
    assert_eq!(
        ZoneError::OffsetOutOfRange.to_string(),
        "a UTC offset must be less than a day",
        "offset"
    );
    assert_eq!(
        ZoneError::ChangesOutOfOrder.to_string(),
        "offset changes must be in ascending order of time",
        "order"
    );
}

#[test]
fn keeps_what_it_was_built_from() {
    let built = zone(3600, &[(10, 0), (20, 7200)]);
    assert_eq!(built.initial_offset_seconds(), 3600, "initial offset");
    assert_eq!(
        built.changes(),
        [change(10, 0), change(20, 7200)],
        "changes"
    );
    assert_eq!(
        ZoneOffsets::UTC,
        ZoneOffsets::fixed(0).unwrap(),
        "UTC is a fixed zero offset"
    );
}

#[test]
fn a_change_applies_from_its_own_instant() {
    let built = zone(3600, &[(10, 0), (20, 7200)]);
    let cases = [
        (i64::MIN, 3600),
        (10 * SECOND - 1, 3600),
        (10 * SECOND, 0),
        (20 * SECOND - 1, 0),
        (20 * SECOND, 7200),
        (i64::MAX, 7200),
    ];
    for (nanos, offset) in cases {
        assert_eq!(
            built.offset_seconds_at(Timestamp(nanos)),
            offset,
            "offset at {nanos}"
        );
    }
}

#[test]
fn stretches_split_a_range_where_the_offset_changes() {
    let built = zone(1, &[(10, 2), (20, 3), (30, 4)]);
    let s = SECOND;
    let cases = [
        (0, 5 * s, vec![stretch(0, 5 * s, 1)]),
        (
            5 * s,
            25 * s,
            vec![
                stretch(5 * s, 10 * s - 1, 1),
                stretch(10 * s, 20 * s - 1, 2),
                stretch(20 * s, 25 * s, 3),
            ],
        ),
        // A change on `min` sets the first offset, and one on `max` starts a last stretch.
        (
            10 * s,
            20 * s,
            vec![stretch(10 * s, 20 * s - 1, 2), stretch(20 * s, 20 * s, 3)],
        ),
        (40 * s, i64::MAX, vec![stretch(40 * s, i64::MAX, 4)]),
    ];
    for (min, max, expected) in cases {
        assert_eq!(
            built.stretches(Timestamp(min), Timestamp(max)),
            expected,
            "{min}..={max}"
        );
    }
}

#[test]
fn first_reaching_in_a_gap_is_the_change() {
    // Clocks jump from 10,000 s to 13,600 s.
    let built = zone(0, &[(10_000, 3600)]);
    let cases = [(9_000, 9_000), (12_000, 10_000), (14_000, 10_400)];
    for (local, utc) in cases {
        assert_eq!(
            built.first_reaching(i128::from(local * SECOND)),
            i128::from(utc * SECOND),
            "local {local} s"
        );
    }
}

#[test]
fn first_reaching_in_an_overlap_is_the_first_pass() {
    // Clocks go back from 13,600 s to 10,000 s, so local 10,000 to 13,600 s happen twice.
    let built = zone(3600, &[(10_000, 0)]);
    let cases = [
        (5_000, 1_400),
        (11_000, 7_400),
        // Clocks never show 13,600 s before the change, so it comes after the repeat.
        (13_600, 13_600),
        (14_000, 14_000),
    ];
    for (local, utc) in cases {
        assert_eq!(
            built.first_reaching(i128::from(local * SECOND)),
            i128::from(utc * SECOND),
            "local {local} s"
        );
    }
}

#[test]
fn first_reaching_finds_the_stretch_among_many_changes() {
    let built = zone(0, &[(-200_000, 3600), (100_000, 0), (300_000, 7200)]);
    let cases = [
        // Before every change, more than a day before the first.
        (-300_000, -300_000),
        // In the stretch that ends at 100,000 s, less than a day before it ends.
        (90_000, 86_400),
        (150_000, 150_000),
        (400_000, 392_800),
    ];
    for (local, utc) in cases {
        assert_eq!(
            built.first_reaching(i128::from(local * SECOND)),
            i128::from(utc * SECOND),
            "local {local} s"
        );
    }
}

#[test]
fn first_reaching_can_pass_the_ends_of_the_timestamp_range() {
    let east = ZoneOffsets::fixed(-3600).unwrap();
    assert_eq!(
        east.first_reaching(i128::from(i64::MAX)),
        i128::from(i64::MAX) + i128::from(3600 * SECOND),
        "past the last timestamp"
    );
    let west = ZoneOffsets::fixed(3600).unwrap();
    assert_eq!(
        west.first_reaching(i128::from(i64::MIN)),
        i128::from(i64::MIN) - i128::from(3600 * SECOND),
        "before the first timestamp"
    );
}

#[test]
fn local_days_and_times() {
    let cases = [
        (0, 0, (0, 0)),
        (0, -1, (-1, NANOS_PER_DAY - SECOND)),
        (NANOS_PER_DAY - SECOND, 1, (1, 0)),
        (-1, 0, (-1, NANOS_PER_DAY - 1)),
        // 2262-04-11 23:47:16.854775807 UTC.
        (i64::MAX, 86_399, (106_752, 85_635_854_775_807)),
        (i64::MIN, -86_399, (-106_753, 764_145_224_192)),
    ];
    for (nanos, offset, expected) in cases {
        assert_eq!(
            local_day_and_time(Timestamp(nanos), offset),
            expected,
            "{nanos} ns at offset {offset}"
        );
    }
}

#[test]
fn local_time_repeats_only_where_clocks_go_back() {
    let back = zone(3600, &[(10_000, 0)]);
    let forward = zone(0, &[(10_000, 3600)]);
    // Clocks go back 160,000 s, from UTC+22:13:20 to UTC-22:13:20, so the two instants of a
    // repeated time are as far apart as offsets under a day allow.
    let far_back = zone(80_000, &[(200_000, -80_000)]);
    let cases = [
        // Local 10,000 to 13,600 s happen twice: from 6,400 to 10,000 s and from 10,000 to
        // 13,600 s.
        (&back, 6_399 * SECOND, false),
        (&back, 6_400 * SECOND, true),
        (&back, 10_000 * SECOND - 1, true),
        (&back, 10_000 * SECOND, true),
        (&back, 13_600 * SECOND - 1, true),
        (&back, 13_600 * SECOND, false),
        // Clocks skip local 10,000 to 13,600 s, so nothing repeats.
        (&forward, 6_400 * SECOND, false),
        (&forward, 10_000 * SECOND - 1, false),
        (&forward, 10_000 * SECOND, false),
        (&forward, 13_600 * SECOND, false),
        // Local 120,000 to 280,000 s happen twice: from 40,000 to 200,000 s and from 200,000 to
        // 360,000 s.
        (&far_back, 40_000 * SECOND - 1, false),
        (&far_back, 41_000 * SECOND, true),
        (&far_back, 359_000 * SECOND, true),
        (&far_back, 360_000 * SECOND, false),
        (&ZoneOffsets::UTC, 0, false),
        (&ZoneOffsets::UTC, i64::MIN, false),
        (&ZoneOffsets::UTC, i64::MAX, false),
    ];
    for (zone, nanos, expected) in cases {
        assert_eq!(
            zone.local_time_repeats(Timestamp(nanos)),
            expected,
            "{nanos} ns in {zone:?}"
        );
    }
}
