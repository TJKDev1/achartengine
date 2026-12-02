//! The results of the plugin's pending host calls, between the Update that brings them and the
//! [`Token`](super::Token) that takes them.

use std::cell::RefCell;
use std::collections::BTreeMap;

use achart_abi::{CallResult, HostError};

thread_local! {
    /// wasm32 without threads has one thread, so the plugin has one of these. Each call the
    /// host answered Pending has an entry until its token takes the result or is dropped.
    static CALLS: RefCell<BTreeMap<u64, Call>> = const { RefCell::new(BTreeMap::new()) };
}

/// Where a pending call is.
enum Call {
    /// Its token waits for the result.
    Waiting,
    /// The result arrived, and the token hasn't taken it.
    Arrived(Result<Vec<u8>, HostError>),
    /// The token was dropped first, so the result is thrown away when it arrives.
    Abandoned,
}

/// Notes that the host answered call `id` with Pending.
pub(crate) fn wait_for(id: u64) {
    CALLS.with_borrow_mut(|calls| calls.insert(id, Call::Waiting));
}

/// Keeps the results an Update brought until their tokens take them.
///
/// # Errors
///
/// If a result is for a call that isn't waiting: one the host never answered Pending, or
/// whose result already came. That host breaks the ABI.
pub(crate) fn arrive(results: Vec<CallResult>) -> Result<(), String> {
    CALLS.with_borrow_mut(|calls| {
        for CallResult { id, outcome } in results {
            match calls.remove(&id) {
                Some(Call::Waiting) => {
                    calls.insert(id, Call::Arrived(outcome));
                }
                Some(Call::Abandoned) => {}
                Some(arrived @ Call::Arrived(_)) => {
                    calls.insert(id, arrived);
                    return Err(format!("result {id} came twice"));
                }
                None => return Err(format!("no host call is waiting for result {id}")),
            }
        }
        Ok(())
    })
}

/// The result of call `id`, if it has arrived, which leaves it with the caller.
pub(crate) fn take(id: u64) -> Option<Result<Vec<u8>, HostError>> {
    CALLS.with_borrow_mut(|calls| match calls.remove(&id) {
        Some(Call::Arrived(outcome)) => Some(outcome),
        Some(waiting @ (Call::Waiting | Call::Abandoned)) => {
            calls.insert(id, waiting);
            None
        }
        None => None,
    })
}

/// Gives up on call `id`: its result is dropped now, or when it arrives.
pub(crate) fn abandon(id: u64) {
    CALLS.with_borrow_mut(|calls| match calls.remove(&id) {
        Some(Call::Waiting | Call::Abandoned) => {
            calls.insert(id, Call::Abandoned);
        }
        Some(Call::Arrived(_)) | None => {}
    });
}
