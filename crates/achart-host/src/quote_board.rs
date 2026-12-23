//! What a source's quotes instance was asked and what it answered (ADR 0102).

use achart_abi::quotes::{QuoteAnswer, Report};
use achart_core::Licence;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;

/// How many reports a quotes instance may make in one update. With 100 answers each, they cover
/// a full set of 500 entries three times over. Each may hold 64 KiB for the host to decode, so
/// the limit bounds the time an update costs beyond its fuel.
pub const MAX_REPORTS_PER_UPDATE: usize = 16;

/// A source's latest answer for an entry.
#[derive(Clone, Debug, PartialEq)]
pub struct Quoted {
    /// The answer.
    pub answer: QuoteAnswer,
    /// What the licence of the source's feed allows. An app that saves or sends the quote, or
    /// hands it to a plugin that could, applies it (ADR 0016).
    pub licence: Licence,
}

/// The entries an instance is to quote and its latest answer for each, which the instance's
/// services fill and its runner reads. It holds an answer only for an entry of the set, so what
/// a plugin can make it hold is bounded.
#[derive(Debug, Default)]
pub(crate) struct QuoteBoard {
    /// The id of the instance's quoted entries call, once it made it.
    pub(crate) call: Option<u64>,
    answers: BTreeMap<String, Option<Quoted>>,
    /// The reports since the last [`start_update`](Self::start_update).
    reports: usize,
    changed: bool,
}

impl QuoteBoard {
    /// Lets the instance make [`MAX_REPORTS_PER_UPDATE`] reports again.
    pub(crate) fn start_update(&mut self) {
        self.reports = 0;
    }

    /// Counts a report, and returns whether the instance may make it.
    pub(crate) fn admit_report(&mut self) -> bool {
        self.reports = self.reports.saturating_add(1);
        self.reports <= MAX_REPORTS_PER_UPDATE
    }

    /// Makes `entries` the set, keeping the answers for those that were in it.
    pub(crate) fn ask(&mut self, entries: &BTreeSet<String>) {
        self.answers.retain(|id, _| entries.contains(id));
        for id in entries {
            self.answers.entry(id.clone()).or_default();
        }
    }

    /// Keeps the answers of `report` for the entries of the set, and drops the others.
    pub(crate) fn report(&mut self, report: Report) {
        for entry in report.answers {
            let Some(kept) = self.answers.get_mut(&entry.id) else {
                continue;
            };
            let quoted = Some(Quoted {
                answer: entry.answer,
                licence: report.licence,
            });
            if *kept != quoted {
                *kept = quoted;
                self.changed = true;
            }
        }
    }

    /// The latest answer for the entry `id`.
    pub(crate) fn answer(&self, id: &str) -> Option<Quoted> {
        self.answers.get(id)?.clone()
    }

    /// Whether an answer changed since the last call.
    pub(crate) fn take_changed(&mut self) -> bool {
        core::mem::take(&mut self.changed)
    }
}
