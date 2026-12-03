use achart_abi::{CallResult, CallValue, ErrorKind, HostError};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{Completion, MemoryStorage, StorageBackend, StorageCall};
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
