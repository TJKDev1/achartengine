use alloc::format;
use alloc::string::ToString as _;
use alloc::vec;
use alloc::vec::Vec;

use achart_abi::catalog::{EntryKind, MAX_ENTRY_BYTES, TimeUnit, Timeframe};
use achart_core::{Setting, Settings};

use super::*;

fn entry(id: &str) -> Entry {
    Entry {
        id: id.into(),
        title: "BTC/USD".into(),
        detail: "Spot".into(),
        kind: EntryKind::Symbol("BTC".into()),
        settings: Settings::new().with("market", Setting::Int(7)),
        timeframes: vec![Timeframe {
            count: 4,
            unit: TimeUnit::Hours,
            settings: Settings::new().with("interval", Setting::Int(240)),
        }],
    }
}

fn page(entries: Vec<Entry>) -> Page {
    Page {
        entries,
        next: Some(vec![1, 2]),
    }
}

#[test]
fn returns_replace_the_payload_and_use_only_advances_activity() {
    let mut index = SymbolIndex::default();
    let original = entry("pair");
    let mut updated = original.clone();
    updated.title = "Trades".into();
    updated.kind = EntryKind::File;
    updated.detail.clear();
    updated.settings = Settings::new();
    updated.timeframes.clear();
    let first = page(vec![original.clone()]);
    for plugin in ["b", "a"] {
        index.record_page(plugin, &first, Timestamp(1)).unwrap();
    }
    assert!(!index.touch("c", "pair", Timestamp(3)));
    assert!(!index.touch("a", "missing", Timestamp(3)));
    assert!(index.touch("a", "pair", Timestamp(8)));
    assert!(index.touch("a", "pair", Timestamp(2)));
    assert_eq!(index.get("a", "pair"), Some((&original, Timestamp(8))));
    let replacement = page(vec![updated.clone()]);
    index.record_page("a", &replacement, Timestamp(5)).unwrap();
    assert_eq!(
        index.entries().collect::<Vec<_>>(),
        [
            ("a", &updated, Timestamp(8)),
            ("b", &original, Timestamp(1))
        ]
    );
    index.record_page("a", &first, Timestamp(9)).unwrap();
    assert_eq!(index.get("a", "pair"), Some((&original, Timestamp(9))));
    assert_eq!(index.activity.len(), 2);

    index.remove_plugin("a");
    assert_eq!(
        index.entries().collect::<Vec<_>>(),
        [("b", &original, Timestamp(1))]
    );
    assert_eq!(
        index.activity,
        BTreeSet::from([(Timestamp(1), ("b".into(), "pair".into()))])
    );
    index.clear();
    assert_eq!(index.entries().len(), 0);
    assert!(index.activity.is_empty());
}

#[test]
fn rejected_pages_leave_existing_entries_and_activity_alone() {
    let mut index = SymbolIndex::default();
    let original = entry("same");
    let valid = page(vec![original.clone()]);
    index.record_page("a", &valid, Timestamp(1)).unwrap();
    let error = index
        .record_page("Bad id", &valid, Timestamp(2))
        .unwrap_err();
    assert_eq!(error, SymbolIndexError::InvalidPluginId);
    assert_eq!(error.to_string(), "invalid catalog plugin id");

    let mut large = entry("large");
    large.detail = "x".repeat(MAX_ENTRY_BYTES);
    for (bad, reason) in [
        (entry(""), CatalogError::IdOutOfRange),
        (original.clone(), CatalogError::RepeatedId),
        (large, CatalogError::EntryTooLarge),
    ] {
        let invalid = page(vec![original.clone(), bad]);
        let error = index.record_page("a", &invalid, Timestamp(3)).unwrap_err();
        assert_eq!(error, SymbolIndexError::InvalidPage(reason));
        assert_eq!(error.to_string(), reason.to_string());
    }
    assert_eq!(
        index.entries().collect::<Vec<_>>(),
        [("a", &original, Timestamp(1))]
    );
    assert_eq!(index.activity.len(), 1);
}

#[test]
fn capacity_counts_all_sources_and_evicts_by_activity_then_identity() {
    let mut index = SymbolIndex::default();
    for batch in 0..400 {
        let entries = (0..50)
            .map(|i| entry(&format!("{batch:03}-{i:02}")))
            .collect();
        index
            .record_page("b", &page(entries), Timestamp(4))
            .unwrap();
    }
    assert_eq!(index.entries().len(), 20_000);
    assert!(index.touch("b", "000-00", Timestamp(6)));
    index
        .record_page("b", &page(vec![entry("000-01")]), Timestamp(5))
        .unwrap();
    assert_eq!(index.entries().len(), 20_000);

    let bytes = index.encode().unwrap();
    let mut index = SymbolIndex::decode(&bytes).unwrap();
    assert_eq!(index.encode().unwrap(), bytes);

    let incoming = page(vec![entry("z")]);
    for stale in [Timestamp(-1), Timestamp(4)] {
        index.record_page("a", &incoming, stale).unwrap();
        assert_eq!(index.get("a", "z"), None);
        assert_eq!(index.entries().len(), 20_000);
    }
    index.record_page("a", &incoming, Timestamp(7)).unwrap();
    assert!(index.get("a", "z").is_some());
    assert!(index.get("b", "000-00").is_some());
    assert!(index.get("b", "000-01").is_some());
    assert_eq!(index.get("b", "000-02"), None);
    assert_eq!(index.entries().len(), 20_000);
    assert_eq!(index.activity.len(), 20_000);
}

fn record(plugin: &[u8], active: i64, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![u8::try_from(plugin.len()).unwrap()];
    bytes.extend_from_slice(plugin);
    bytes.extend_from_slice(&active.to_le_bytes());
    bytes.extend_from_slice(&u16::try_from(payload.len()).unwrap().to_le_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

fn answer(entries: Vec<Entry>) -> Vec<u8> {
    CatalogAnswer::Page(Page {
        entries,
        next: None,
    })
    .encode()
    .unwrap()
}

#[test]
fn cache_orders_keys_and_keeps_activity_but_drops_cursors() {
    let mut index = SymbolIndex::default();
    assert_eq!(index.encode().unwrap(), b"ASI\x01\0\0");
    assert_eq!(
        SymbolIndex::decode(b"ASI\x01\0\0").unwrap().entries().len(),
        0
    );
    let returned = page(vec![entry("pair")]);
    for plugin in ["b", "a"] {
        index
            .record_page(plugin, &returned, Timestamp(i64::MIN))
            .unwrap();
    }
    assert!(index.touch("a", "pair", Timestamp(i64::MAX)));
    let payload = answer(returned.entries);
    let mut expected = b"ASI\x01\x02\0".to_vec();
    expected.extend(record(b"a", i64::MAX, &payload));
    expected.extend(record(b"b", i64::MIN, &payload));
    assert_eq!(index.encode().unwrap(), expected);
    let restored = SymbolIndex::decode(&expected).unwrap();
    assert_eq!(restored.entries, index.entries);
    assert_eq!(restored.activity, index.activity);

    for len in 0..expected.len() {
        assert!(SymbolIndex::decode(&expected[..len]).is_none(), "{len}");
    }
    expected.push(0);
    assert!(SymbolIndex::decode(&expected).is_none());
}

#[test]
fn cache_rejects_bad_headers_keys_and_answers() {
    use achart_abi::catalog::Problem;

    for header in [b"ASI\x02\0\0", b"BAD\x01\0\0"] {
        assert!(SymbolIndex::decode(header).is_none());
    }
    let payload = answer(vec![entry("pair")]);
    let mut repeated = b"ASI\x01\x02\0".to_vec();
    for active in [1, 2] {
        repeated.extend(record(b"a", active, &payload));
    }
    assert!(SymbolIndex::decode(&repeated).is_none());

    let problem = CatalogAnswer::Problem {
        problem: Problem::Denied,
        message: String::new(),
    };
    let cursor = CatalogAnswer::Page(page(vec![entry("pair")]));
    for bad in [
        record(b"A", 0, &payload),
        record(&[0xff], 0, &payload),
        record(b"a", 0, &problem.encode().unwrap()),
        record(b"a", 0, &cursor.encode().unwrap()),
        record(b"a", 0, &answer(vec![])),
        record(b"a", 0, &answer(vec![entry("a"), entry("b")])),
        record(b"a", 0, &[0xc1]),
        record(b"a", 0, &[payload, vec![0]].concat()),
    ] {
        let mut bytes = b"ASI\x01\x01\0".to_vec();
        bytes.extend(&bad);
        assert!(SymbolIndex::decode(&bytes).is_none(), "{bad:?}");
    }
}

#[test]
fn cache_limits_count_and_record_size() {
    let mut bytes = b"ASI\x01".to_vec();
    bytes.extend_from_slice(&20_001_u16.to_le_bytes());
    for id in 0..20_001 {
        bytes.extend(record(b"a", 0, &answer(vec![entry(&id.to_string())])));
    }
    assert!(SymbolIndex::decode(&bytes).is_none());

    let mut large = entry("pair");
    large.detail = "x".repeat(512);
    let room = MAX_ENTRY_BYTES + 4 - answer(vec![large.clone()]).len();
    large.detail.push_str(&"x".repeat(room));
    // A longer MessagePack tag still says Page, but exceeds the cache record limit.
    let payload = answer(vec![large.clone()]);
    let mut oversized = payload.clone();
    oversized.insert(1, 0xcc);
    assert!(CatalogAnswer::decode(&oversized).is_ok());
    let mut invalid = b"ASI\x01\x01\0".to_vec();
    invalid.extend(record(b"a", 0, &oversized));
    assert!(SymbolIndex::decode(&invalid).is_none());

    let plugin = "a".repeat(achart_abi::manifest::MAX_ID_LEN);
    let mut index = SymbolIndex::default();
    index
        .record_page(&plugin, &page(vec![large]), Timestamp(0))
        .unwrap();
    let bytes = index.encode().unwrap();
    assert_eq!(
        MAX_SYMBOL_INDEX_BYTES,
        6 + (bytes.len() - 6) * MAX_INDEXED_SYMBOLS
    );
    assert_eq!(SymbolIndex::decode(&bytes).unwrap().entries, index.entries);

    let mut full = b"ASI\x01".to_vec();
    full.extend_from_slice(&20_000_u16.to_le_bytes());
    for id in 0..20_000 {
        let source = format!("{id:064}");
        full.extend(record(source.as_bytes(), 0, &payload));
    }
    assert_eq!(full.len(), MAX_SYMBOL_INDEX_BYTES);
    assert_eq!(SymbolIndex::decode(&full).unwrap().entries().len(), 20_000);
    full.push(0);
    assert!(SymbolIndex::decode(&full).is_none());
}
