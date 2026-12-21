//! Share file and setup folder loading, import preview, atomic import and export (ADR 0062).
//!
//! Single share files and setup folders are validated strictly as data:
//! - Files over 1 MiB are refused; setup folders reject escaping paths and symlinks, cap at 1,000
//!   files and 16 MiB total, and skip `.wasm` and other non-share files with warnings.
//! - [`Host::preview_share`](crate::Host::preview_share) and
//!   [`Host::preview_setup`](crate::Host::preview_setup) inspect the target workspace, schemas and
//!   grants without modifying anything, marking the three ADR 0062 high-risk changes: nodes
//!   upstream of a live broker's gated `LIVE_ORDERS` input, `str` fields of plugins granted `net`
//!   or `user-hosts`, and added study-set nodes whose plugin holds permissions.
//! - [`Host::import_share`](crate::Host::import_share) and
//!   [`Host::import_setup`](crate::Host::import_setup) apply the preview lines the user kept
//!   ([`Keep`], [`SetupKeep`]) in one labeled undo group (rolling back atomically on error) and
//!   copy theme, preset and defaults files safely into [`UserShareFolders`] without modifying
//!   source files.
//! - Export helpers write user-selected values while omitting all `local` fields and host-only
//!   theme tokens.

mod apply;
mod export;
mod folder;
mod keep;
mod presets;
mod preview;

pub use achart_host::PresetId;
pub use presets::{PresetChoice, PresetError};

pub use apply::{ImportOutcome, SetupImportOutcome, ShareImportError};
pub use export::{ShareExportError, export_overlay, export_theme};
pub use folder::{
    DEFAULTS_FOLDER, MAX_SETUP_BYTES, MAX_SETUP_FILES, MAX_SHARE_FILE_BYTES, NamedShare,
    PRESETS_FOLDER, ReadSetup, SETUP_MANIFEST, SetupError, SetupWarning, ShareFileError,
    UserShareFolders, read_setup_folder, read_share_file,
};
pub use keep::{ImportLine, Keep, LineNeed, SetupKeep};
pub use preview::{
    IgnoredLocal, ImportPreview, ImportTarget, MigrationNote, PlannedChange, PlannedChart,
    PlannedNode, PlannedToken, PluginIssue, RiskMark, SetupImportPreview, SetupImportTarget,
    upstream_of_live_brokers,
};

use achart_core::{ChartId, NodeId, Owner};

use crate::Host;

/// Returns the first 0-input node owned by `chart`, used as the default `"chart"` input source for
/// study-set import and export.
pub(super) fn chart_source_node(host: &Host, chart: ChartId) -> Option<NodeId> {
    host.graph()
        .owned_by(Owner::Chart(chart))
        .into_iter()
        .find(|&node| host.graph().inputs(node).is_some_and(<[_]>::is_empty))
}

#[cfg(test)]
mod tests;
