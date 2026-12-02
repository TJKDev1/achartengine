//! The results of the plugin's pending host calls, between the Update that brings them and the
//! [`Token`](super::Token) that takes them.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use achart_abi::{CallResult, HostError};

thread_local! {
    /// wasm32 without threads has one thread, so the plugin has one of these.
    static CALLS: RefCell<Calls> = const {
        RefCell::new(Calls {
            waiting: BTreeMap::new(),
            abandoned: BTreeSet::new(),
        })
    };
}

struct Calls {
    /// Each call the host answered Pending whose token is alive, with its result once it
    /// arrives, until the token takes it.
    waiting: BTreeMap<u64, Option<Result<Vec<u8>, HostError>>>,
    /// The calls whose token was dropped while the host still held the result, and that the
    /// host couldn't be told to forget. Their results are thrown away when they arrive.
    abandoned: BTreeSet<u64>,
}

/// Notes that the host answered call `id` with Pending.
pub(crate) fn wait_for(id: u64) {
    CALLS.with_borrow_mut(|calls| calls.waiting.insert(id, None));
}

/// Keeps the results an Update brought until their tokens take them.
///
/// # Errors
///
/// If a result is for a call that isn't waiting: one the host never answered Pending, or
/// whose result already came. That host breaks the ABI. The results before that one are kept.
pub(crate) fn arrive(results: Vec<CallResult>) -> Result<(), String> {
    CALLS.with_borrow_mut(|calls| {
        for CallResult { id, outcome } in results {
            if calls.abandoned.remove(&id) {
                continue;
            }
            let Some(slot) = calls.waiting.get_mut(&id) else {
                return Err(format!("no host call is waiting for result {id}"));
            };
            if slot.is_some() {
                return Err(format!("result {id} came twice"));
            }
            *slot = Some(outcome);
        }
        Ok(())
    })
}

/// The result of call `id`, if it has arrived, which leaves it with the caller.
pub(crate) fn take(id: u64) -> Option<Result<Vec<u8>, HostError>> {
    CALLS.with_borrow_mut(|calls| {
        let outcome = calls.waiting.get_mut(&id)?.take()?;
        calls.waiting.remove(&id);
        Some(outcome)
    })
}

/// Stops waiting for call `id`, and drops its result if it has arrived. Returns whether the
/// host still holds the result.
pub(crate) fn stop_waiting(id: u64) -> bool {
    CALLS.with_borrow_mut(|calls| matches!(calls.waiting.remove(&id), Some(None)))
}

/// Throws away call `id`'s result when it arrives.
pub(crate) fn throw_away(id: u64) {
    CALLS.with_borrow_mut(|calls| calls.abandoned.insert(id));
}
