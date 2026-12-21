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
