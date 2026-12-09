//! Headless core of AChartEngine.
//!
//! The core owns the data model, the dataflow graph and the journal. Scales and the rest of the
//! view live in `achart-view` (ADR 0013). The core never touches a window, a GPU or the wall
//! clock, and it must compile to `wasm32-unknown-unknown`. See `docs/DESIGN.md` for the full
//! architecture.
//!
//! The crate is `no_std` + `alloc` (ADR 0002), so I/O, threads and OS APIs are compile errors
//! here rather than review comments.

#![no_std]

extern crate alloc;

pub mod calendar;
mod change;
mod column;
mod dataset;
mod description;
mod drawing;
mod graph;
mod hash;
mod journal;
mod meta;
mod recompute;
mod rng;
mod schema;
mod validity;

pub use change::{Change, first_changed_row};
pub use column::{Column, ColumnType, ColumnValues, StrValues, Timestamp};
pub use dataset::{Dataset, DatasetError, EditError};
pub use description::{NodeDescription, NodeFactory};
pub use drawing::{Drawing, DrawingId};
pub use graph::{
    ConnectError, Connection, Context, Graph, Input, InputPort, LoadError, Loaded, MAX_LOADED_ID,
    Node, NodeError, NodeId, OutputPort, ReplaceError, ReplayError, RestartError, RunError,
    SavedGraph, SavedNode, Unbuilt, Unconnected, UndoError,
};
pub use journal::{HostEdit, Journal, JournalEntry, JournalStep};
pub use meta::{ColumnMeta, Licence, LicenceRule, Precision, Unit};
pub use recompute::{Recompute, Recomputed};
pub use rng::Rng;
pub use schema::{ColumnSpec, Schema, SchemaMismatch};
pub use validity::Validity;

/// Version of this crate, as set in `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_is_set() {
        assert!(
            !VERSION.is_empty(),
            "crate version must come from Cargo.toml"
        );
    }
}
