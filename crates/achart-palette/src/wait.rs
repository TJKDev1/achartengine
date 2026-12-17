//! The Enter wait while loading catalogs answer (ADR 0075).
//!
//! When the user presses Enter before every catalog the query went to has answered, and the user
//! has not moved the selection manually, the palette waits up to [`CATALOG_WAIT_TIMEOUT_NANOS`]
//! (1.5 seconds). When the last pending catalog answers or the deadline elapses, the palette runs
//! whatever row is then first. Any key typed during the wait cancels it.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use achart_abi::manifest::Manifest;
use achart_abi::palette::Scope;
use achart_core::Timestamp;

use crate::routing::{CATALOG_WAIT_TIMEOUT_NANOS, CatalogRoute, route_catalog};

#[cfg(test)]
mod tests;

/// Whether the user has manually moved selection away from the default Enter row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionState {
    /// Selection still tracks the default Enter target.
    Default,
    /// The user explicitly moved selection to a row.
    UserMoved,
}

/// Whether the palette search box currently holds a non-empty query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryState {
    /// Query text is empty or whitespace-only.
    Empty,
    /// Query text contains at least one non-whitespace character.
    NonEmpty,
}

/// Active Enter-wait window with explicit start and deadline timestamps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnterWait {
    /// Timestamp when the user pressed Enter.
    pub started_at: Timestamp,
    /// Deadline at `started_at + 1.5s`, after which the palette stops waiting and runs the first
    /// row.
    pub deadline: Timestamp,
}

/// Decision returned by [`CatalogWait::on_enter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnterDecision {
    /// Run the selected or default row immediately.
    RunNow,
    /// Hold execution until pending catalogs answer or `deadline` arrives.
    Waiting {
        /// When the 1.5-second wait expires.
        deadline: Timestamp,
    },
}

/// Resolution returned when a catalog answers or time advances via [`CatalogWait::on_tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitResolution {
    /// No Enter wait was active.
    Idle,
    /// An Enter wait is still active; keep waiting.
    StillWaiting,
    /// Pending catalogs finished or the deadline passed; run whatever row is now first.
    RunFirst,
}

/// Tracks in-flight catalogs for the current query and any pending Enter wait (ADR 0075).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogWait {
    pending: BTreeSet<String>,
    waiting: Option<EnterWait>,
}

impl CatalogWait {
    /// Idle tracker with no pending catalogs and no active Enter wait.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pending: BTreeSet::new(),
            waiting: None,
        }
    }

    /// Replaces the pending catalog set for a new query and clears any prior Enter wait.
    pub fn start_query(&mut self, pending_catalogs: impl IntoIterator<Item = String>) {
        self.pending = pending_catalogs.into_iter().collect();
        self.waiting = None;
    }

    /// Clears both pending catalogs and any active wait (e.g. when the palette closes).
    pub fn reset(&mut self) {
        self.pending.clear();
        self.waiting = None;
    }

    /// Number of catalogs still loading for the current query.
    #[must_use]
    pub fn pending_count(&self) -> usize {
        self.pending.len()
    }

    /// Whether an Enter wait is currently active.
    #[must_use]
    pub const fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// Active wait state, if any.
    #[must_use]
    pub const fn wait(&self) -> Option<EnterWait> {
        self.waiting
    }

    /// Decides whether pressing Enter at `now` runs immediately or enters the 1.5 s catalog wait.
    ///
    /// Waits only when `query` is [`QueryState::NonEmpty`], `selection` is
    /// [`SelectionState::Default`], and at least one catalog that received the query has not yet
    /// answered. Repeated Enter presses while already waiting keep the original deadline.
    pub fn on_enter(
        &mut self,
        now: Timestamp,
        selection: SelectionState,
        query: QueryState,
    ) -> EnterDecision {
        if query == QueryState::Empty
            || selection == SelectionState::UserMoved
            || self.pending.is_empty()
        {
            self.waiting = None;
            return EnterDecision::RunNow;
        }
        if let Some(existing) = self.waiting {
            if now >= existing.deadline {
                self.waiting = None;
                return EnterDecision::RunNow;
            }
            return EnterDecision::Waiting {
                deadline: existing.deadline,
            };
        }
        let deadline = Timestamp(now.0.saturating_add(CATALOG_WAIT_TIMEOUT_NANOS));
        self.waiting = Some(EnterWait {
            started_at: now,
            deadline,
        });
        EnterDecision::Waiting { deadline }
    }

    /// Marks `plugin_id`'s catalog as answered and resolves any active Enter wait once all
    /// pending catalogs have answered.
    pub fn on_catalog_answered(&mut self, plugin_id: &str) -> WaitResolution {
        self.pending.remove(plugin_id);
        if self.waiting.is_none() {
            return WaitResolution::Idle;
        }
        if self.pending.is_empty() {
            self.waiting = None;
            WaitResolution::RunFirst
        } else {
            WaitResolution::StillWaiting
        }
    }

    /// Checks whether an active Enter wait has reached its deadline at `now`.
    pub fn on_tick(&mut self, now: Timestamp) -> WaitResolution {
        let Some(wait) = self.waiting else {
            return WaitResolution::Idle;
        };
        if now >= wait.deadline {
            self.waiting = None;
            WaitResolution::RunFirst
        } else {
            WaitResolution::StillWaiting
        }
    }

    /// Cancels any active Enter wait (called when the user types a key, moves selection, or
    /// presses Escape). Returns whether a wait was active.
    pub fn cancel(&mut self) -> bool {
        self.waiting.take().is_some()
    }
}

/// Computes the `(plugin_id, query)` catalog requests to send for `scope` and `query`, respecting
/// ADR 0075's privacy rules (outside `@`, only catalogs without network are included).
#[must_use]
pub fn catalog_queries<'a>(
    catalogs: impl IntoIterator<Item = (&'a str, &'a Manifest)>,
    scope: Option<Scope>,
    query: &str,
) -> Vec<(String, String)> {
    let mut requests = Vec::new();
    for (plugin_id, manifest) in catalogs {
        if let CatalogRoute::Query(routed) = route_catalog(manifest, scope, query) {
            requests.push((String::from(plugin_id), routed));
        }
    }
    requests
}
