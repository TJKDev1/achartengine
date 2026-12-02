//! Plugin host of AChartEngine.
//!
//! The host implements the plugin ABI (ADR 0001): the [`Runtime`] trait that backends implement,
//! [`copy_in`] and [`copy_out`], which move buffers through plugin memory, [`read_manifest`],
//! which reads what a plugin is before it runs, [`PluginNode`], which runs a compute plugin
//! as a node of the graph, and [`HostServices`], which answers a plugin's host calls and keeps
//! its [`Logs`] (ADR 0014), allowing only what its [`Grants`] allow (DESIGN §8). The app keeps
//! each plugin's private store in a [`StorageBackend`] (ADR 0021), and a [`NodeLink`] carries
//! the results of a plugin's storage calls from its services to its node.
//!
//! The host doesn't execute WASM itself: a [`Runtime`] backend does, so this crate has no
//! wasmtime dependency and builds for `wasm32` (ADR 0005). `achart-host-wasmtime` is the native
//! backend.
//!
//! The crate is `no_std` + `alloc`, under the same rules as `achart-core` (ADR 0002).

#![no_std]

extern crate alloc;

mod grants;
mod link;
mod manifest_section;
mod memory;
mod node;
mod runtime;
mod services;
mod storage;
#[cfg(test)]
mod test_runtime;

/// The level of a [`LogLine`].
pub use achart_abi::LogLevel;
/// The types of a plugin's manifest, which [`read_manifest`] returns (ADR 0012).
pub use achart_abi::manifest;
pub use grants::Grants;
pub use link::NodeLink;
pub use manifest_section::read_manifest;
pub use memory::{Region, copy_in, copy_out};
pub use node::PluginNode;
pub use runtime::{HostCall, Limits, Plugin, PluginError, Runtime};
pub use services::{
    HostServices, LogLine, Logs, MAX_HOST_CALL_BYTES, MAX_LOG_BYTES, MAX_LOG_LINES,
};
pub use storage::{Completion, MAX_STORAGE_KEY_BYTES, MemoryStorage, StorageBackend, StorageCall};
