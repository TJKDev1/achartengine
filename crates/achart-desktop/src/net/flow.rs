//! How far a stream's thread may read ahead of the event loop.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use super::Tuning;

/// The messages a stream's thread has reported and the event loop hasn't taken yet. The
/// thread waits before it reports past [`Tuning::unread_bytes`] or [`Tuning::unread_events`],
/// so the server's sends back up in the socket instead of in the app's memory while the loop
/// is busy. Once the loop has taken them, the host's own limits on what a node hasn't read
/// apply (ADR 0024).
#[derive(Debug)]
pub(super) struct Flow {
    state: Mutex<State>,
    changed: Condvar,
    max_bytes: usize,
    max_events: usize,
}

#[derive(Debug, Default)]
struct State {
    bytes: usize,
    events: usize,
    /// Set once the stream is closed, which stops any wait.
    closing: bool,
}

impl Flow {
    pub(super) fn new(tuning: Tuning) -> Self {
        Self {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            max_bytes: tuning.unread_bytes,
            max_events: tuning.unread_events,
        }
    }

    /// Waits until a message of `bytes` fits, and counts it. Returns `false`, counting
    /// nothing, once the stream is closed. A message larger than the limit fits once nothing
    /// else is waiting, so it can't wait forever.
    pub(super) fn reserve(&self, bytes: usize) -> bool {
        let mut state = self.lock();
        while !state.closing && !self.fits(&state, bytes) {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if state.closing {
            return false;
        }
        state.bytes += bytes;
        state.events += 1;
        true
    }

    /// The event loop took a message of `bytes`.
    pub(super) fn release(&self, bytes: usize) {
        let mut state = self.lock();
        state.bytes = state.bytes.saturating_sub(bytes);
        state.events = state.events.saturating_sub(1);
        self.changed.notify_all();
    }

    /// The stream is closed: stop any wait, and refuse what comes after.
    pub(super) fn close(&self) {
        self.lock().closing = true;
        self.changed.notify_all();
    }

    /// Whether the stream is closed.
    pub(super) fn is_closing(&self) -> bool {
        self.lock().closing
    }

    fn fits(&self, state: &State, bytes: usize) -> bool {
        state.events < self.max_events
            && (state.bytes == 0 || state.bytes.saturating_add(bytes) <= self.max_bytes)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
