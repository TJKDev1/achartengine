//! The results of the plugin's pending host calls, between the Update that brings them and the
//! [`Token`](super::Token), [`Connection`](super::net::Connection) or
//! [`Subscription`](super::bus::Subscription) that takes them.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};

use achart_abi::orders::OrderNews;
use achart_abi::{CallResult, CallValue, HostError, SocketEvent};

/// A call's value, or why it failed.
pub(crate) type Outcome = Result<Vec<u8>, HostError>;

thread_local! {
    /// wasm32 without threads has one thread, so the plugin has one of these.
    static CALLS: RefCell<Calls> = const {
        RefCell::new(Calls {
            waiting: BTreeMap::new(),
            abandoned: BTreeMap::new(),
        })
    };
}

struct Calls {
    /// Each call the host answered Pending whose token or connection is alive, with what has
    /// arrived for it.
    waiting: BTreeMap<u64, Waiting>,
    /// The calls whose token or connection was dropped while the host still held results, and
    /// that the host couldn't be told to forget, with whether each is a stream. Their results
    /// are thrown away as they arrive, until the last.
    abandoned: BTreeMap<u64, Kind>,
}

/// Whether a call has one result or a stream of them, and what ends the stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Once,
    /// A connection's or event stream's events, which a failure or a Closed event ends.
    Stream,
    /// A subscription's messages, which only a failure ends.
    Subscription,
    /// The news of an order, which a failure or the last of them ends.
    Order,
}

impl Kind {
    /// Whether `outcome` is the last result a call of this kind gets.
    fn ends(self, outcome: &Outcome) -> bool {
        match self {
            Self::Once => true,
            Self::Stream => ends_stream(outcome),
            Self::Subscription => outcome.is_err(),
            Self::Order => outcome.as_ref().map_or(true, |bytes| {
                OrderNews::decode(bytes).is_ok_and(|news| news.is_last())
            }),
        }
    }
}

enum Waiting {
    /// A call with one result, once it arrives.
    Once(Option<Outcome>),
    /// A connection's events or a subscription's messages that haven't been read, oldest
    /// first, and whether the last of them has arrived.
    Stream {
        kind: Kind,
        events: VecDeque<Outcome>,
        ended: bool,
    },
}

/// Notes that the host answered call `id` with Pending.
pub(crate) fn wait_for(id: u64, kind: Kind) {
    let waiting = match kind {
        Kind::Once => Waiting::Once(None),
        Kind::Stream | Kind::Subscription | Kind::Order => Waiting::Stream {
            kind,
            events: VecDeque::new(),
            ended: false,
        },
    };
    CALLS.with_borrow_mut(|calls| calls.waiting.insert(id, waiting));
}

/// Keeps the results an Update brought until their tokens and connections take them.
///
/// # Errors
///
/// If a result is for a call that isn't waiting: one the host never answered Pending, whose
/// result already came, or whose stream already ended. That host breaks the ABI. The results
/// before that one are kept.
pub(crate) fn arrive(results: Vec<CallResult>) -> Result<(), String> {
    CALLS.with_borrow_mut(|calls| {
        for CallResult { id, outcome } in results {
            if let Some(&kind) = calls.abandoned.get(&id) {
                if kind.ends(&outcome) {
                    calls.abandoned.remove(&id);
                }
                continue;
            }
            match calls.waiting.get_mut(&id) {
                None | Some(Waiting::Stream { ended: true, .. }) => {
                    return Err(format!("no host call is waiting for result {id}"));
                }
                Some(Waiting::Once(Some(_))) => return Err(format!("result {id} came twice")),
                Some(Waiting::Once(slot)) => *slot = Some(outcome),
                Some(Waiting::Stream {
                    kind,
                    events,
                    ended,
                }) => {
                    *ended = kind.ends(&outcome);
                    events.push_back(outcome);
                }
            }
        }
        Ok(())
    })
}

/// Whether `outcome` is the last a connection gets: a failure, or a Closed event. `arrive`
/// must know before the plugin reads the event, to refuse a result that comes after it and to
/// tell `stop_waiting` whether the host still holds the stream, so it decodes the event here
/// and the connection decodes it again when it reads it.
fn ends_stream(outcome: &Outcome) -> bool {
    outcome.as_ref().map_or(true, |bytes| {
        SocketEvent::decode(bytes).is_ok_and(|event| event.ends_stream())
    })
}

/// The result of call `id`, if it has arrived, which leaves it with the caller.
pub(crate) fn take(id: u64) -> Option<Outcome> {
    CALLS.with_borrow_mut(|calls| {
        let Waiting::Once(slot) = calls.waiting.get_mut(&id)? else {
            return None;
        };
        let outcome = slot.take()?;
        calls.waiting.remove(&id);
        Some(outcome)
    })
}

/// The oldest unread event of connection `id`, if one has arrived, which leaves it with the
/// caller.
pub(crate) fn take_event(id: u64) -> Option<Outcome> {
    CALLS.with_borrow_mut(|calls| {
        let Waiting::Stream { events, ended, .. } = calls.waiting.get_mut(&id)? else {
            return None;
        };
        let event = events.pop_front()?;
        if *ended && events.is_empty() {
            calls.waiting.remove(&id);
        }
        Some(event)
    })
}

/// Stops waiting for call `id`, and drops what has arrived for it. Returns whether the host
/// still holds results for it.
pub(crate) fn stop_waiting(id: u64) -> bool {
    CALLS.with_borrow_mut(|calls| {
        matches!(
            calls.waiting.remove(&id),
            Some(Waiting::Once(None) | Waiting::Stream { ended: false, .. })
        )
    })
}

/// Throws away call `id`'s results as they arrive, until its last.
pub(crate) fn throw_away(id: u64, kind: Kind) {
    CALLS.with_borrow_mut(|calls| calls.abandoned.insert(id, kind));
}
