//! Headless core of AChartEngine.
//!
//! The core owns the data model, the dataflow graph and the journal. Scales and the rest of the
//! view live in `achart-view` (ADR 0013). The core never touches a window, a GPU or the wall
//! clock, and it must compile to `wasm32-unknown-unknown`. See `docs/DESIGN.md` for the full
//! architecture.
//!
//! The crate is `no_std` + `alloc` (ADR 0002), so I/O, threads and OS APIs are compile errors
//! here rather than review comments.
//!
//! # Example
//!
//! A one-node graph that publishes three daily closes, keyed by time:
//!
//! ```
//! use achart_core::{
//!     Change, Column, ColumnSpec, ColumnType, ColumnValues, Context, Dataset, Graph, Input,
//!     Node, NodeDescription, NodeError, Schema, Timestamp,
//! };
//!
//! let times = [(2026, 1, 5), (2026, 1, 6), (2026, 1, 7)]
//!     .into_iter()
//!     .map(|(year, month, day)| Timestamp::from_date(year, month, day))
//!     .collect::<Option<Vec<_>>>()
//!     .ok_or("no such date")?;
//! let closes = Dataset::new(
//!     vec![
//!         Column::new("t", ColumnValues::Timestamp(times)),
//!         Column::new("close", ColumnValues::F64(vec![101.5, 102.25, 100.75])),
//!     ],
//!     Some("t"),
//! )?;
//! assert_eq!(closes.row_count(), 3);
//!
//! // A source: no inputs. It resets its output to the dataset when it starts over, which it
//! // does on its first step and after a restart or a replace.
//! #[derive(Debug)]
//! struct FixedCloses(Dataset);
//!
//! impl Node for FixedCloses {
//!     fn inputs(&self) -> Vec<Schema> {
//!         Vec::new()
//!     }
//!
//!     fn outputs(&self) -> Vec<Schema> {
//!         vec![Schema {
//!             columns: vec![
//!                 ColumnSpec::new("t", ColumnType::Timestamp),
//!                 ColumnSpec::new("close", ColumnType::F64),
//!             ],
//!             key: Some(ColumnType::Timestamp),
//!             tags: Vec::new(),
//!         }]
//!     }
//!
//!     fn update(
//!         &mut self,
//!         context: &mut Context<'_>,
//!         _inputs: &[Input<'_>],
//!     ) -> Result<Vec<Vec<Change>>, NodeError> {
//!         if context.starting_over() {
//!             Ok(vec![vec![Change::Reset(self.0.clone())]])
//!         } else {
//!             Ok(vec![Vec::new()])
//!         }
//!     }
//! }
//!
//! let mut graph = Graph::new();
//! let description = NodeDescription {
//!     kind: "fixed-closes".into(),
//!     settings: Vec::new(),
//!     settings_version: 1,
//! };
//! let source = graph.add_node(Box::new(FixedCloses(closes.clone())), description);
//! assert!(graph.step(Timestamp(0)).is_ok());
//! assert_eq!(graph.output(source.output(0)), Some(&closes));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![no_std]

extern crate alloc;

mod blocks;
pub mod calendar;
mod change;
mod chart;
mod column;
mod dataset;
mod description;
mod drawing;
mod graph;
mod hash;
mod journal;
mod layer;
mod meta;
mod recompute;
mod rng;
mod schema;
mod series;
pub mod settings;
mod validity;

pub use blocks::{BLOCK_SIZE, F64Block, F64Blocks, RowExtremes};
pub use change::{Change, SentEnd, changes_from_row, first_changed_row};
pub use chart::{
    AddOwnedError, ChartError, ChartId, ChartState, MAX_CHART_ID, MAX_WINDOW_ID, Owner, OwnerError,
    WindowId,
};
pub use column::{Column, ColumnType, ColumnValues, StrValues, Timestamp};
pub use dataset::{Dataset, DatasetError, EditError};
pub use description::{NodeDescription, NodeFactory};
pub use drawing::{Drawing, DrawingError, DrawingId, DrawingPlacement};
pub use graph::{
    AbandonError, AppEdit, ConnectError, Connection, Context, DroppedDrawing, Edge, Graph,
    HistoryDropped, Input, InputPort, LoadError, Loaded, MAX_LOADED_ID, MigrationError, Missing,
    Node, NodeError, NodeId, NodeMigration, OutputPort, OutputVersion, RepairError, Repaired,
    ReplaceError, ReplayError, RestartError, RunError, SavedEdit, SavedGraph, SavedHistory,
    SavedNode, SavedSeries, SavedStep, Unbuilt, Unconnected, UndoError, Unplaced, Walked,
};
pub use journal::{HostEdit, Journal, JournalEntry, JournalStep};
pub use layer::{LayerError, LayerScope, SettingsLayer};
pub use meta::{ColumnMeta, Licence, LicenceRule, Precision, Unit};
pub use recompute::{Recompute, Recomputed};
pub use rng::Rng;
pub use schema::{ColumnSpec, Schema, SchemaMismatch};
pub use series::{AxisId, MAX_SERIES_ID, PaneId, Placement, Series, SeriesError, SeriesId};
pub use settings::{Setting, SettingError, Settings};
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
