use achart_abi::{CallResult, CallValue, ErrorKind, HostError};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::{Completion, MemoryStorage, ModuleDigest, PaletteStorage, StorageBackend, StorageCall};
use crate::NodeLink;
use crate::link::Inbox;

/// A backend's calls, with a link to read their results from.
struct Calls {
    link: NodeLink,
    next_id: u64,
}

impl Calls {
    fn new() -> Self {
        Self {
            link: NodeLink::default(),
            next_id: 0,
        }
    }

    fn done<T>(&mut self) -> Completion<T> {
        let inbox: Inbox = self.link.inbox().clone();
        self.next_id += 1;
        Completion::new(self.next_id - 1, inbox)
    }

    /// The outcome of the one call that finished since the last look.
    fn outcome(&self) -> Result<Vec<u8>, HostError> {
        let results = self.link.take_results();
        let [result] = &results[..] else {
            panic!("expected one result, got {results:?}");
        };
        result.outcome.clone()
    }
}

fn set(storage: &mut MemoryStorage, calls: &mut Calls, key: &str, value: &[u8]) {
    let call = StorageCall::Set {
        key: key.into(),
        value: value.to_vec(),
        done: calls.done(),
    };
    storage.start("test.cache", call);
}

fn encoded<T: CallValue>(value: &T) -> Vec<u8> {
    value.encode().unwrap()
}

#[test]
fn a_store_holds_what_was_set_until_it_is_deleted() {
    let mut storage = MemoryStorage::new(100);
    let mut calls = Calls::new();
    set(&mut storage, &mut calls, "a", &[1, 2]);
    assert_eq!(calls.outcome(), Ok(encoded(&())), "set");
    let get = StorageCall::Get {
        key: "a".into(),
        done: calls.done(),
    };
    storage.start("test.cache", get);
    assert_eq!(calls.outcome(), Ok(encoded(&Some(vec![1_u8, 2]))), "get");
    let delete = StorageCall::Delete {
        key: "a".into(),
        done: calls.done(),
    };
    storage.start("test.cache", delete);
    assert_eq!(calls.outcome(), Ok(encoded(&())), "delete");
    assert_eq!(storage.get("test.cache", "a"), None, "gone");
    assert_eq!(storage.bytes("test.cache"), 0, "its bytes are freed");
    let delete_again = StorageCall::Delete {
        key: "a".into(),
        done: calls.done(),
    };
    storage.start("test.cache", delete_again);
    assert_eq!(
        calls.outcome(),
        Ok(encoded(&())),
        "deleting nothing succeeds"
    );
}

#[test]
fn keys_are_listed_in_byte_order() {
    let mut storage = MemoryStorage::new(100);
    let mut calls = Calls::new();
    for key in ["b", "a", "B"] {
        set(&mut storage, &mut calls, key, &[]);
    }
    calls.link.take_results();
    storage.start("test.cache", StorageCall::Keys { done: calls.done() });
    let keys: Vec<String> = ["B", "a", "b"].map(String::from).to_vec();
    assert_eq!(calls.outcome(), Ok(encoded(&keys)));
    storage.start("test.empty", StorageCall::Keys { done: calls.done() });
    assert_eq!(
        calls.outcome(),
        Ok(encoded(&Vec::<String>::new())),
        "a plugin that stored nothing"
    );
}

#[test]
fn a_set_past_the_quota_fails_and_keeps_the_old_value() {
    // "a" and 9 bytes fill a quota of 10.
    let mut storage = MemoryStorage::new(10);
    let mut calls = Calls::new();
    set(&mut storage, &mut calls, "a", &[0; 9]);
    assert_eq!(calls.outcome(), Ok(encoded(&())), "exactly the quota");
    set(&mut storage, &mut calls, "a", &[1; 5]);
    assert_eq!(
        calls.outcome(),
        Ok(encoded(&())),
        "a smaller value in its place"
    );
    assert_eq!(
        storage.bytes("test.cache"),
        6,
        "the old value's bytes are freed"
    );
    set(&mut storage, &mut calls, "b", &[2; 4]);
    assert_eq!(
        calls.outcome(),
        Err(HostError {
            kind: ErrorKind::TooLarge,
            message: "storing 5 bytes would make the store 11 bytes, past its quota of 10".into(),
        }),
        "one byte too many"
    );
    assert_eq!(storage.get("test.cache", "a"), Some(&[1; 5][..]));
    assert_eq!(storage.get("test.cache", "b"), None);
    assert_eq!(storage.bytes("test.cache"), 6);
    set(&mut storage, &mut calls, "b", &[2; 4]);
    assert!(calls.outcome().is_err(), "still past");
    let mut other = Calls::new();
    let call = StorageCall::Set {
        key: "b".into(),
        value: vec![2; 4],
        done: other.done(),
    };
    storage.start("test.other", call);
    assert_eq!(
        other.outcome(),
        Ok(encoded(&())),
        "each plugin has its own quota"
    );
}

#[test]
fn a_completion_finishes_once() {
    let mut calls = Calls::new();
    let done: Completion<()> = calls.done();
    done.finish(Ok(()));
    assert_eq!(
        calls.link.take_results(),
        [CallResult {
            id: 0,
            outcome: Ok(vec![0xc0]),
        }],
        "finishing doesn't also count as dropping"
    );
}

#[test]
fn a_completion_shows_its_id_and_whether_it_finished() {
    let mut calls = Calls::new();
    let done: Completion<()> = calls.done();
    assert_eq!(
        alloc::format!("{done:?}"),
        "Completion { id: 0, finished: false }"
    );
}

#[test]
fn memory_storage_clear_drops_only_one_plugins_store() {
    let mut storage = MemoryStorage::new(100);
    let mut calls = Calls::new();
    set(&mut storage, &mut calls, "a", &[1, 2]);
    let other = StorageCall::Set {
        key: "b".into(),
        value: vec![9],
        done: calls.done(),
    };
    storage.start("test.other", other);
    calls.link.take_results();

    assert_eq!(storage.clear("test.cache"), Ok(()), "clear succeeds");
    assert_eq!(
        storage.clear("test.missing"),
        Ok(()),
        "clearing missing store succeeds"
    );

    assert_eq!(storage.keys("test.cache"), Vec::<String>::new(), "cleared");
    assert_eq!(storage.bytes("test.cache"), 0, "bytes reset");
    assert_eq!(
        storage.get("test.other", "b"),
        Some(&[9][..]),
        "other plugin untouched"
    );
}

#[test]
fn module_digest_matches_sha256_and_round_trips_bytes() {
    let abc = [
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22,
        0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00,
        0x15, 0xad,
    ];
    let digest = ModuleDigest::of(b"abc");
    assert_eq!(digest.as_bytes(), &abc, "FIPS 180-2 vector for abc");
    assert_eq!(
        ModuleDigest::from_bytes(abc),
        digest,
        "from_bytes round-trips"
    );
    assert_ne!(
        ModuleDigest::of(b"abc"),
        ModuleDigest::of(b"xyz"),
        "distinct modules hash differently"
    );
}

#[test]
fn palette_storage_refuses_calls_until_bound_to_a_module() {
    let mut storage = PaletteStorage::new(MemoryStorage::new(100));
    let mut calls = Calls::new();
    let expected = Err(HostError {
        kind: ErrorKind::Failed,
        message: "the plugin's palette store isn't bound to a module".into(),
    });
    let ops = [
        StorageCall::Get {
            key: "k".into(),
            done: calls.done(),
        },
        StorageCall::Set {
            key: "k".into(),
            value: vec![1],
            done: calls.done(),
        },
        StorageCall::Delete {
            key: "k".into(),
            done: calls.done(),
        },
        StorageCall::Keys { done: calls.done() },
    ];
    for op in ops {
        storage.start("test.palette", op);
        assert_eq!(calls.outcome(), expected, "unbound call fails");
    }
    assert_eq!(
        storage.backend().bytes("test.palette"),
        0,
        "nothing reached the inner backend"
    );
}

fn set_in<B: StorageBackend>(
    storage: &mut B,
    plugin: &str,
    calls: &mut Calls,
    key: &str,
    value: &[u8],
) {
    let call = StorageCall::Set {
        key: key.into(),
        value: value.to_vec(),
        done: calls.done(),
    };
    storage.start(plugin, call);
}

#[test]
fn palette_storage_keeps_data_for_same_module_and_clears_when_module_changes() {
    let mut inner = MemoryStorage::new(100);
    let mut calls = Calls::new();
    // Stale data left in the inner backend with no recorded module must be cleared on bind.
    set_in(&mut inner, "test.palette", &mut calls, "stale", b"old");
    calls.link.take_results();

    let mut storage = PaletteStorage::new(inner);
    let v1 = ModuleDigest::of(b"wasm-v1");
    let v2 = ModuleDigest::of(b"wasm-v2");
    assert_eq!(storage.module("test.palette"), None, "not bound yet");
    assert_eq!(
        storage.bind_module("test.palette", v1),
        Ok(true),
        "first bind clears"
    );
    assert_eq!(
        storage.backend().keys("test.palette"),
        Vec::<String>::new(),
        "stale key cleared"
    );
    assert_eq!(storage.module("test.palette"), Some(v1), "v1 bound");

    set_in(&mut storage, "test.palette", &mut calls, "query", b"btc");
    assert_eq!(calls.outcome(), Ok(encoded(&())), "v1 writes");
    assert_eq!(
        storage.bind_module("test.other", v1),
        Ok(true),
        "bind other plugin"
    );
    set_in(&mut storage, "test.other", &mut calls, "keep", b"yes");
    assert_eq!(calls.outcome(), Ok(encoded(&())), "other writes");

    assert_eq!(
        storage.bind_module("test.palette", v1),
        Ok(false),
        "re-binding the same module keeps the store"
    );
    assert_eq!(
        storage.backend().get("test.palette", "query"),
        Some(b"btc".as_slice()),
        "stored value stays"
    );

    assert_eq!(
        storage.bind_module("test.palette", v2),
        Ok(true),
        "a changed module clears the store"
    );
    assert_eq!(storage.module("test.palette"), Some(v2), "v2 bound");
    assert_eq!(
        storage.backend().keys("test.palette"),
        Vec::<String>::new(),
        "v1's keys are gone"
    );
    assert_eq!(
        storage.backend().get("test.other", "keep"),
        Some(b"yes".as_slice()),
        "other plugin's palette store stays intact"
    );
}

#[test]
fn palette_storage_restores_saved_bindings_and_clear_unbinds() {
    let v1 = ModuleDigest::of(b"wasm-v1");
    let v2 = ModuleDigest::of(b"wasm-v2");
    let mut inner = MemoryStorage::new(100);
    let mut calls = Calls::new();
    inner.start(
        "test.palette",
        StorageCall::Set {
            key: "k".into(),
            value: b"v".to_vec(),
            done: calls.done(),
        },
    );
    calls.link.take_results();

    let mut saved = BTreeMap::new();
    saved.insert(String::from("test.palette"), v1);
    let mut storage = PaletteStorage::with_modules(inner, saved);
    assert_eq!(storage.modules().get("test.palette"), Some(&v1), "restored");
    assert_eq!(
        storage.bind_module("test.palette", v1),
        Ok(false),
        "same module across restart keeps the store"
    );
    assert_eq!(
        storage.backend().get("test.palette", "k"),
        Some(b"v".as_slice()),
        "value kept across restart"
    );

    assert_eq!(storage.clear("test.palette"), Ok(()), "clear succeeds");
    assert_eq!(storage.module("test.palette"), None, "clear drops binding");
    assert_eq!(
        storage.backend().keys("test.palette"),
        Vec::<String>::new(),
        "clear empties store"
    );
    storage.start("test.palette", StorageCall::Keys { done: calls.done() });
    assert!(
        calls.outcome().is_err(),
        "unbound after clear until bound again"
    );
    assert_eq!(
        storage.bind_module("test.palette", v2),
        Ok(true),
        "re-bind to v2"
    );
}

/// A backend whose `clear` can be switched to fail with a fixed error.
struct FailingClear {
    inner: MemoryStorage,
    clear_error: RefCell<Option<HostError>>,
}

impl StorageBackend for FailingClear {
    fn start(&mut self, plugin: &str, call: StorageCall) {
        self.inner.start(plugin, call);
    }

    fn clear(&mut self, plugin: &str) -> Result<(), HostError> {
        if let Some(error) = self.clear_error.borrow().as_ref() {
            return Err(error.clone());
        }
        self.inner.clear(plugin)
    }
}

fn failing_palette_storage() -> PaletteStorage<FailingClear> {
    PaletteStorage::new(FailingClear {
        inner: MemoryStorage::new(100),
        clear_error: RefCell::new(None),
    })
}

fn disk_clear_error() -> HostError {
    HostError {
        kind: ErrorKind::Failed,
        message: "couldn't remove store: permission denied".into(),
    }
}

#[test]
fn palette_storage_failed_clear_unbinds_blocks_reads_and_retries_cleanly() {
    let (v1, v2) = (ModuleDigest::of(b"wasm-v1"), ModuleDigest::of(b"wasm-v2"));
    let disk_error = disk_clear_error();
    let mut storage = failing_palette_storage();
    let mut calls = Calls::new();

    assert_eq!(storage.bind_module("test.palette", v1), Ok(true), "bind v1");
    set_in(&mut storage, "test.palette", &mut calls, "query", b"secret");
    assert_eq!(calls.outcome(), Ok(encoded(&())), "v1 writes");

    // Failing clear must return Err, drop v1, omit v2 from `modules()`, and block `start`.
    storage
        .backend()
        .clear_error
        .replace(Some(disk_error.clone()));
    assert_eq!(
        storage.bind_module("test.palette", v2),
        Err(disk_error),
        "bind_module propagates clear error"
    );
    assert_eq!(
        storage.module("test.palette"),
        None,
        "prior binding dropped"
    );
    assert!(
        !storage.modules().contains_key("test.palette"),
        "v2 omitted"
    );
    storage.start(
        "test.palette",
        StorageCall::Get {
            key: "query".into(),
            done: calls.done(),
        },
    );
    assert_eq!(
        calls.outcome(),
        Err(HostError {
            kind: ErrorKind::Failed,
            message: "the plugin's palette store isn't bound to a module".into(),
        }),
        "reads blocked while unbound"
    );

    // Once clear succeeds on retry, stale v1 data is wiped and v2 binds cleanly.
    storage.backend().clear_error.replace(None);
    assert_eq!(storage.bind_module("test.palette", v2), Ok(true), "retry");
    assert_eq!(storage.module("test.palette"), Some(v2), "v2 bound");
    assert_eq!(
        storage.modules().get("test.palette"),
        Some(&v2),
        "persisted"
    );
    assert_eq!(
        storage.backend().inner.keys("test.palette"),
        Vec::<String>::new()
    );
    storage.start("test.palette", StorageCall::Keys { done: calls.done() });
    assert_eq!(calls.outcome(), Ok(encoded(&Vec::<String>::new())), "empty");
}

#[test]
fn palette_storage_clear_propagates_backend_error_and_unbinds() {
    let v1 = ModuleDigest::of(b"wasm-v1");
    let disk_error = disk_clear_error();
    let mut storage = failing_palette_storage();

    assert_eq!(storage.bind_module("test.other", v1), Ok(true), "bind v1");
    storage
        .backend()
        .clear_error
        .replace(Some(disk_error.clone()));
    assert_eq!(
        storage.clear("test.other"),
        Err(disk_error),
        "clear propagates backend error"
    );
    assert_eq!(
        storage.module("test.other"),
        None,
        "clear unbinds even when backend clear fails"
    );
}
