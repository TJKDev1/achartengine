//! How a worker thread wakes the event loop when it has something to report.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// What wakes the event loop: on the desktop, sending an event through winit's
/// `EventLoopProxy`. It may be called from any thread.
type Ring = Box<dyn Fn() + Send>;

/// Wakes the event loop once for each batch of reports. A ring while one is pending does
/// nothing, since the loop's next [`deliver`](super::Network::deliver) takes every report
/// that has arrived by then, so a feed of a thousand messages a second doesn't send the loop a
/// thousand events.
#[derive(Clone, Default)]
pub(crate) struct Wake(Arc<Inner>);

#[derive(Default)]
struct Inner {
    /// Whether a ring hasn't been delivered yet.
    pending: AtomicBool,
    /// `None` until the event loop starts. Reports that arrive before then wait for the first
    /// step, which delivers them.
    ring: Mutex<Option<Ring>>,
}

impl Wake {
    /// Calls `ring` from now on to wake the event loop.
    pub(crate) fn set(&self, ring: impl Fn() + Send + 'static) {
        *self.0.ring.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(ring));
    }

    /// Wakes the event loop, unless a wake is pending.
    pub(crate) fn ring(&self) {
        if self.0.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        if let Some(ring) = &*self.0.ring.lock().unwrap_or_else(PoisonError::into_inner) {
            ring();
        }
    }

    /// Marks the pending wake as delivered, so the next ring wakes the loop again.
    pub(crate) fn clear(&self) {
        self.0.pending.swap(false, Ordering::AcqRel);
    }
}

impl fmt::Debug for Wake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Wake")
            .field("pending", &self.0.pending.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}
