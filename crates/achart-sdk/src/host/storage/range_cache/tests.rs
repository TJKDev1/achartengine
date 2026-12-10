use core::marker::PhantomData;
use core::ops::Range;

use achart_abi::{CallResult, CallValue};
use achart_core::{Column, ColumnValues, Dataset, EditError, Timestamp};

use super::super::super::{ErrorKind, HostError, Token, results};
use super::{
    CacheError, CachedRange, CachedRead, Entry, KeysRead, ListRead, MAX_RANGES, Opening,
    RangeCache, StoredRead, covers, decode_list, decode_rows, drop_oldest, encode_list,
    encode_rows, join_ranges, next_generation, opened, overlapping, unlisted_rows,
};

/// A token for call `id`, as `start` makes when the host answers Pending. Each test runs on
/// its own thread, so each has its own results.
fn token<T>(id: u64) -> Token<T> {
    results::wait_for(id, results::Kind::Once);
    Token {
        id,
        value: PhantomData,
    }
}

/// Has the host answer call `id` with `value`.
fn answer<T: CallValue>(id: u64, value: &T) {
    let outcome = Ok(value.encode().unwrap());
    results::arrive(vec![CallResult { id, outcome }]).unwrap();
}

/// Has the host fail call `id`.
fn fail(id: u64) {
    let outcome = Err(failed());
    results::arrive(vec![CallResult { id, outcome }]).unwrap();
}

fn failed() -> HostError {
    HostError {
        kind: ErrorKind::Failed,
        message: "the disk is full".into(),
    }
}

fn entry(from: i64, to: i64, generation: u64) -> Entry {
    Entry {
        from: Timestamp(from),
        to: Timestamp(to),
        generation,
    }
}

fn span(from: i64, to: i64) -> Range<Timestamp> {
    Timestamp(from)..Timestamp(to)
}

/// A cache under `h` whose list and keys are being read by calls 1 and 2.
fn opening() -> RangeCache {
    RangeCache {
        prefix: "h".into(),
        opening: Some(Opening {
            list: ListRead::Reading(token(1)),
            keys: KeysRead::Reading(token(2)),
        }),
        ranges: None,
        next_generation: 0,
        storing: Vec::new(),
        dropped: Vec::new(),
        listing: Vec::new(),
    }
}

/// A ready cache under `h` holding `ranges`.
fn ready(ranges: Vec<Entry>) -> RangeCache {
    RangeCache {
        prefix: "h".into(),
        opening: None,
        next_generation: next_generation(&ranges),
        ranges: Some(ranges),
        storing: Vec::new(),
        dropped: Vec::new(),
        listing: Vec::new(),
    }
}

/// Bars at `times`, each with a close of its time plus a half, so a bar shows where it came
/// from.
fn bars_at(times: &[i32]) -> Dataset {
    let closes = times.iter().map(|&time| f64::from(time) + 0.5).collect();
    let times = times.iter().map(|&time| Timestamp(time.into())).collect();
    Dataset::new(
        vec![
            Column::new("time", ColumnValues::Timestamp(times)),
            Column::new("close", ColumnValues::F64(closes)),
        ],
        Some("time"),
    )
    .unwrap()
}

#[test]
fn the_list_is_a_version_byte_then_three_little_endian_words_per_range() {
    let ranges = [entry(-5, 3, 7), entry(i64::MIN, i64::MAX, u64::MAX - 1)];
    let bytes = encode_list(&ranges);
    assert_eq!(decode_list(&bytes), Some(ranges.to_vec()), "a round trip");
    assert_eq!(
        encode_list(&[entry(1, 2, 3)]),
        [
            &[1][..],
            &[1, 0, 0, 0, 0, 0, 0, 0],
            &[2, 0, 0, 0, 0, 0, 0, 0],
            &[3, 0, 0, 0, 0, 0, 0, 0],
        ]
        .concat(),
        "version 1, then from, to and the generation"
    );
    assert_eq!(decode_list(&[1]), Some(Vec::new()), "an empty list");
    let full: Vec<_> = (0..MAX_RANGES as u64).map(|g| entry(0, 1, g)).collect();
    assert_eq!(decode_list(&encode_list(&full)), Some(full), "a full list");
}

#[test]
fn a_list_of_another_version_or_damaged_is_ignored() {
    let one = encode_list(&[entry(1, 2, 0)]);
    let mut other_version = one.clone();
    other_version[0] = 2;
    let cut_short = &one[..one.len() - 1];
    let mut extra_word = one.clone();
    extra_word.extend([0; 8]);
    for (bytes, case) in [
        (&[][..], "no version byte"),
        (&other_version, "another version"),
        (cut_short, "a byte short of a range"),
        (&extra_word, "a word more than a range"),
        (
            &encode_list(&[entry(2, 2, 0)]),
            "a range that ends where it starts",
        ),
        (
            &encode_list(&[entry(3, 2, 0)]),
            "a range that ends before it starts",
        ),
        (
            &encode_list(&[entry(1, 2, 4), entry(5, 6, 4)]),
            "a generation listed twice",
        ),
        (
            &encode_list(&[entry(1, 2, u64::MAX)]),
            "the last generation, which the cache never gives",
        ),
        (
            &encode_list(
                &(0..=MAX_RANGES as u64)
                    .map(|g| entry(0, 1, g))
                    .collect::<Vec<_>>(),
            ),
            "more ranges than the list holds",
        ),
    ] {
        assert_eq!(decode_list(bytes), None, "{case}");
    }
}

#[test]
fn ranges_cover_a_span_only_without_a_hole() {
    let stored = [entry(40, 100, 0), entry(100, 110, 1), entry(0, 20, 2)];
    for (from, to, expected, case) in [
        (40, 110, true, "two ranges that meet"),
        (50, 60, true, "inside one range"),
        (40, 100, true, "a whole range, whose end is exclusive"),
        (40, 111, false, "past the last range"),
        (39, 100, false, "before the first range"),
        (10, 50, false, "across the hole from 20 to 40"),
        (20, 40, false, "the hole itself"),
        (0, 20, true, "the range stored last, out of order"),
        (110, 110, true, "an empty span"),
    ] {
        assert_eq!(covers(&stored, &span(from, to)), expected, "{case}");
    }
    assert!(!covers(&[], &span(0, 1)), "nothing stored");
}

#[test]
fn only_the_ranges_that_hold_part_of_a_span_are_read() {
    let stored = [entry(0, 20, 0), entry(40, 100, 1), entry(100, 110, 2)];
    let read = |from, to| {
        overlapping(&stored, &span(from, to))
            .map(|entry| entry.generation)
            .collect::<Vec<_>>()
    };
    assert_eq!(read(20, 100), [1], "ranges that only touch the span's ends");
    assert_eq!(read(19, 101), [0, 1, 2], "a time of each is in the span");
}

#[test]
fn joined_ranges_hold_each_row_once() {
    for (parts, expected, case) in [
        (
            vec![(span(40, 100), &[40, 50, 90][..]), (span(100, 110), &[100])],
            &[40, 50, 90, 100][..],
            "ranges that meet",
        ),
        (
            vec![(span(40, 110), &[40, 50, 100]), (span(40, 100), &[40, 50])],
            &[40, 50, 100],
            "a range inside another",
        ),
        (
            vec![(span(0, 60), &[0, 40, 50]), (span(40, 110), &[40, 50, 100])],
            &[0, 40, 50, 100],
            "ranges that overlap",
        ),
        (
            vec![
                (span(40, 70), &[]),
                (span(20, 50), &[20]),
                (span(70, 90), &[80]),
            ],
            &[20, 80],
            "a range the feed had no rows in",
        ),
    ] {
        let parts = parts
            .into_iter()
            .map(|(range, times)| (range, bars_at(times)))
            .collect();
        assert_eq!(join_ranges(parts), Ok(bars_at(expected)), "{case}");
    }
}

#[test]
fn ranges_that_dont_join_are_refused() {
    assert_eq!(join_ranges(Vec::new()), Err(CacheError::NothingToJoin));
    let unkeyed = Dataset::new(
        vec![Column::new("close", ColumnValues::F64(vec![1.0]))],
        None,
    )
    .unwrap();
    assert_eq!(
        join_ranges(vec![(span(10, 20), bars_at(&[10])), (span(0, 10), unkeyed)]),
        Err(CacheError::NotKeyedByTime)
    );
    let times = ColumnValues::Timestamp(vec![Timestamp(0)]);
    let other_columns = Dataset::new(vec![Column::new("time", times)], Some("time")).unwrap();
    assert_eq!(
        join_ranges(vec![
            (span(10, 20), bars_at(&[10])),
            (span(0, 10), other_columns),
        ]),
        Err(CacheError::Join(EditError::ColumnsDiffer))
    );
}

#[test]
fn only_the_caches_unlisted_rows_are_deleted() {
    let stored = [
        "h/ranges",
        "h/rows/0",
        "h/rows/1",
        "h/rows/01",
        "h/rows/x",
        "h/rows/",
        "h/rows/2/3",
        "hx/rows/4",
        "other/rows/5",
        "h/rows/6",
    ]
    .map(String::from);
    assert_eq!(
        unlisted_rows("h", &stored, &[entry(0, 1, 0)]),
        [1, 6],
        "keys under h/rows/ named by a generation the list lacks"
    );
}

#[test]
fn a_cache_opens_once_it_knows_its_list() {
    let stored = ["h/rows/0", "h/rows/1"].map(String::from);
    let listed = vec![entry(0, 1, 0)];
    for (listed, stored, expected, case) in [
        (
            Some(listed.clone()),
            Some(&stored[..]),
            Some((listed.clone(), vec![1])),
            "deletes the rows its list lacks",
        ),
        (
            Some(listed.clone()),
            None,
            Some((listed.clone(), Vec::new())),
            "without the keys, deletes nothing",
        ),
        (
            None,
            Some(&stored[..]),
            Some((Vec::new(), vec![0, 1])),
            "a list it can't read is ignored, and its rows deleted",
        ),
        (None, None, None, "neither the list nor the keys"),
    ] {
        assert_eq!(opened("h", listed, stored), expected, "{case}");
    }
}

#[test]
fn new_ranges_take_a_generation_past_every_listed_one() {
    assert_eq!(next_generation(&[]), 0);
    assert_eq!(next_generation(&[entry(0, 1, 3), entry(1, 2, 1)]), 4);
    assert_eq!(next_generation(&[entry(0, 1, u64::MAX)]), u64::MAX);
    let mut cache = ready(vec![entry(0, 1, u64::MAX - 1)]);
    assert_eq!(
        cache.next_entry(span(1, 2)),
        None,
        "every generation is used"
    );
    cache.next_generation = u64::MAX - 1;
    assert_eq!(
        cache.next_entry(span(1, 2)),
        Some(entry(1, 2, u64::MAX - 1))
    );
}

#[test]
fn a_ranges_key_holds_its_times_then_the_plugins_bytes() {
    let stored = encode_rows(&entry(1, 2, 9), b"rows");
    let expected = [
        &[1, 0, 0, 0, 0, 0, 0, 0][..],
        &[2, 0, 0, 0, 0, 0, 0, 0],
        b"rows",
    ]
    .concat();
    assert_eq!(stored, expected, "from and to, then the bytes");
    assert_eq!(decode_rows(&span(1, 2), &stored), Some(b"rows".to_vec()));
    assert_eq!(decode_rows(&span(1, 3), &stored), None, "another range's");
    assert_eq!(decode_rows(&span(0, 2), &stored), None, "another start");
    assert_eq!(decode_rows(&span(1, 2), &stored[..15]), None, "cut short");
}

#[test]
fn a_full_list_drops_the_ranges_stored_longest_ago() {
    let mut ranges = vec![
        entry(0, 1, 5),
        entry(1, 2, 2),
        entry(2, 3, 9),
        entry(3, 4, 3),
    ];
    assert_eq!(drop_oldest(&mut ranges, 4), Vec::<u64>::new(), "not full");
    assert_eq!(
        drop_oldest(&mut ranges, 2),
        [2, 3],
        "the lowest generations"
    );
    assert_eq!(
        ranges,
        [entry(0, 1, 5), entry(2, 3, 9)],
        "the rest, in order"
    );

    let mut cache = ready((0..).take(MAX_RANGES).map(|g| entry(0, 1, g)).collect());
    cache.storing.push((entry(5, 6, 9999), token(7)));
    answer(7, &());
    cache.join_stored();
    assert_eq!(cache.dropped, [0], "its key waits for a list without it");
    let ranges = cache.ranges.unwrap();
    assert_eq!(ranges.len(), MAX_RANGES, "a range joined and one left");
    assert_eq!(ranges.first(), Some(&entry(0, 1, 1)), "generation 0 left");
    assert_eq!(
        ranges.last(),
        Some(&entry(5, 6, 9999)),
        "the new one joined"
    );
}

#[test]
fn the_cache_is_ready_once_the_list_and_keys_arrive() {
    let mut cache = opening();
    assert_eq!(cache.poll(), Ok(()));
    assert!(!cache.is_ready(), "nothing arrived");
    answer(1, &Some(encode_list(&[entry(10, 20, 3)])));
    assert_eq!(cache.poll(), Ok(()));
    assert!(!cache.is_ready(), "the keys haven't arrived");
    answer(2, &vec![String::from("h/rows/3")]);
    assert_eq!(cache.poll(), Ok(()));
    assert!(cache.is_ready(), "both arrived");
    assert_eq!(cache.ranges, Some(vec![entry(10, 20, 3)]));
    assert_eq!(cache.next_generation, 4);
    assert!(cache.opening.is_none());
}

#[test]
fn an_empty_store_opens_an_empty_cache() {
    let mut cache = opening();
    answer(1, &None::<Vec<u8>>);
    fail(2);
    assert_eq!(cache.poll(), Ok(()), "the keys aren't needed");
    assert_eq!(cache.ranges, Some(Vec::new()));
}

#[test]
fn a_list_the_host_cant_read_leaves_the_cache_closed() {
    let mut cache = opening();
    fail(1);
    assert_eq!(cache.poll(), Err(CacheError::Host(failed())));
    assert!(cache.is_ready(), "the source can load without it");
    assert_eq!(cache.poll(), Ok(()), "the failure is reported once");
    assert_eq!(cache.ranges, None, "the cache stays closed");
    assert_eq!(cache.read(span(0, 1)).map(|read| read.is_some()), Ok(false));
    cache.store(span(0, 1), b"rows");
    assert_eq!(cache.next_generation, 0, "it stores nothing");
}

#[test]
fn an_unreadable_list_without_keys_leaves_the_cache_closed() {
    let mut cache = opening();
    answer(1, &Some(vec![2]));
    fail(2);
    assert_eq!(cache.poll(), Ok(()));
    assert!(cache.is_ready(), "it stops waiting");
    assert_eq!(cache.ranges, None, "and closes");
}

#[test]
fn a_range_joins_the_list_only_once_its_bytes_are_stored() {
    let mut cache = ready(vec![entry(0, 10, 0)]);
    cache.storing = vec![
        (entry(10, 20, 1), token(3)),
        (entry(20, 30, 2), token(4)),
        (entry(30, 40, 3), token(5)),
    ];
    answer(4, &());
    fail(5);
    assert_eq!(cache.poll(), Ok(()));
    assert_eq!(
        cache.ranges,
        Some(vec![entry(0, 10, 0), entry(20, 30, 2)]),
        "the stored range joined, and the failed one didn't"
    );
    assert_eq!(cache.storing.len(), 1, "one write is under way");
    answer(3, &());
    cache.poll().unwrap();
    assert_eq!(
        cache.ranges,
        Some(vec![entry(0, 10, 0), entry(20, 30, 2), entry(10, 20, 1)])
    );
    assert!(cache.storing.is_empty());
}

#[test]
fn a_cache_reads_and_stores_only_once_ready() {
    let mut cache = opening();
    assert_eq!(cache.read(span(0, 1)).map(|read| read.is_some()), Ok(false));
    cache.store(span(0, 1), b"rows");
    assert!(cache.storing.is_empty());
    assert_eq!(cache.next_generation, 0);
}

#[test]
fn a_span_the_ranges_dont_cover_isnt_read() {
    let cache = ready(vec![entry(0, 10, 0)]);
    assert_eq!(
        cache.read(span(0, 11)).map(|read| read.is_some()),
        Ok(false)
    );
    for empty in [span(5, 5), span(6, 5)] {
        let read = cache.read(empty.clone()).map(|read| read.is_some());
        assert_eq!(read, Ok(false), "{empty:?} is empty");
    }
    // Natively the host can't be asked, so a span the ranges cover fails at the call.
    let read = cache.read(span(0, 10)).map(|read| read.is_some());
    assert_eq!(read.map_err(|error| error.kind), Err(ErrorKind::Failed));
}

#[test]
fn a_write_the_host_refuses_leaves_the_range_out() {
    let mut cache = ready(vec![entry(0, 10, 0)]);
    cache.store(span(10, 20), b"rows");
    cache.store(span(20, 20), b"");
    assert!(cache.storing.is_empty(), "natively the host refuses");
    assert_eq!(cache.next_generation, 1, "no generation was taken");
}

#[test]
fn forgetting_a_span_drops_the_ranges_in_it() {
    let mut cache = ready(vec![entry(0, 10, 0), entry(10, 20, 1), entry(20, 30, 2)]);
    cache.storing = vec![(entry(5, 15, 3), token(3)), (entry(30, 40, 4), token(4))];
    cache.forget(span(9, 20));
    assert_eq!(
        cache.ranges,
        Some(vec![entry(20, 30, 2)]),
        "ranges that only touch the span's ends stay"
    );
    assert_eq!(
        cache.dropped,
        [0, 1],
        "their keys wait for a list without them"
    );
    let storing: Vec<_> = cache.storing.iter().map(|(entry, _)| *entry).collect();
    assert_eq!(
        storing,
        [entry(30, 40, 4)],
        "a write under way is dropped too, and no list waits for it"
    );
    cache.forget(span(25, 26));
    assert_eq!(cache.ranges, Some(Vec::new()));
    assert_eq!(cache.dropped, [0, 1, 2]);
    assert_eq!(cache.next_generation, 3, "generations aren't reused");
    cache.forget(span(100, 200));
    assert_eq!(cache.dropped, [0, 1, 2], "nothing more to drop");
}

#[test]
fn a_dropped_ranges_key_is_deleted_once_a_list_without_it_is_stored() {
    let mut cache = ready(vec![entry(0, 10, 5)]);
    cache.dropped = vec![1, 2, 3];
    cache.listing = vec![
        (token(3), vec![1]),
        (token(4), vec![1, 2]),
        (token(5), vec![1, 2, 3]),
    ];
    fail(4);
    answer(3, &());
    cache.poll().unwrap();
    assert_eq!(cache.dropped, [2, 3], "the stored list didn't name 1");
    assert_eq!(cache.listing.len(), 1, "the failed write doesn't count");
    answer(5, &());
    cache.poll().unwrap();
    assert!(cache.dropped.is_empty(), "nor 2 and 3");
    assert!(cache.listing.is_empty());
    assert_eq!(cache.ranges, Some(vec![entry(0, 10, 5)]));
}

#[test]
fn a_stored_range_replaces_the_listed_ranges_inside_it() {
    let mut cache = ready(vec![
        entry(40, 100, 0),
        entry(0, 50, 1),
        entry(40, 110, 2),
        entry(100, 120, 3),
    ]);
    cache.storing = vec![(entry(40, 110, 4), token(3))];
    answer(3, &());
    cache.poll().unwrap();
    assert_eq!(
        cache.ranges,
        Some(vec![entry(0, 50, 1), entry(100, 120, 3), entry(40, 110, 4)]),
        "those inside it left, an equal one too; those it overlaps stay"
    );
    assert_eq!(cache.dropped, [0, 2]);
}

#[test]
fn a_stored_range_takes_the_next_generation() {
    let mut cache = ready(vec![entry(0, 10, 4)]);
    assert_eq!(cache.next_entry(span(10, 20)), Some(entry(10, 20, 5)));
    assert_eq!(cache.next_entry(span(20, 20)), None, "an empty range");
    cache.ranges = None;
    assert_eq!(
        cache.next_entry(span(10, 20)),
        None,
        "a cache that hasn't opened"
    );
}

#[test]
fn a_read_gives_the_bytes_once_all_arrive() {
    let mut read = CachedRead {
        reads: vec![
            StoredRead {
                range: span(0, 10),
                token: token(3),
                bytes: None,
            },
            StoredRead {
                range: span(10, 20),
                token: token(4),
                bytes: None,
            },
        ],
    };
    assert_eq!(read.take(), Ok(None));
    answer(4, &Some(encode_rows(&entry(10, 20, 1), b"later")));
    assert_eq!(read.take(), Ok(None), "one read is under way");
    answer(3, &Some(encode_rows(&entry(0, 10, 0), b"earlier")));
    let ranges = vec![
        CachedRange {
            range: span(0, 10),
            bytes: b"earlier".to_vec(),
        },
        CachedRange {
            range: span(10, 20),
            bytes: b"later".to_vec(),
        },
    ];
    assert_eq!(read.take(), Ok(Some(ranges)));
    assert_eq!(read.take(), Ok(Some(Vec::new())), "given once");
}

#[test]
fn a_read_of_lost_rows_fails() {
    let stored_read = |id| CachedRead {
        reads: vec![StoredRead {
            range: span(0, 10),
            token: token(id),
            bytes: None,
        }],
    };
    let mut lost = stored_read(3);
    answer(3, &None::<Vec<u8>>);
    assert_eq!(lost.take(), Err(CacheError::Lost(span(0, 10))));
    let mut replaced = stored_read(5);
    answer(5, &Some(encode_rows(&entry(0, 11, 0), b"rows")));
    let another = replaced.take();
    assert_eq!(
        another,
        Err(CacheError::Lost(span(0, 10))),
        "another range's"
    );
    let mut failing = stored_read(4);
    fail(4);
    assert_eq!(failing.take(), Err(CacheError::Host(failed())));
}

#[test]
fn each_error_says_what_went_wrong() {
    for (error, message) in [
        (
            CacheError::Host(failed()),
            "the cache couldn't read the store: the disk is full",
        ),
        (
            CacheError::Lost(span(-1, 5)),
            "the store lost the cached rows from -1 up to 5",
        ),
        (CacheError::NothingToJoin, "no cached ranges to join"),
        (
            CacheError::NotKeyedByTime,
            "the cached rows aren't keyed by time",
        ),
        (
            CacheError::Join(EditError::ColumnsDiffer),
            "the cached ranges didn't join: ",
        ),
    ] {
        assert!(error.to_string().starts_with(message), "{error:?}");
    }
}
