//! Rust SDK for AChartEngine plugins.
//!
//! A plugin is a WASM module that speaks the plugin ABI (ADR 0001). With this crate, a compute
//! plugin is an ordinary [`Node`](achart_core::Node) and a function that builds it from the
//! node's settings. [`compute_plugin!`] exports that function to the host:
//!
//! ```
//! use achart_sdk::Settings;
//! use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
//!
//! /// A node with no ports, to keep the example short.
//! #[derive(Debug)]
//! struct Nothing;
//!
//! impl Recompute for Nothing {
//!     fn inputs(&self) -> Vec<Schema> {
//!         Vec::new()
//!     }
//!
//!     fn outputs(&self) -> Vec<Schema> {
//!         Vec::new()
//!     }
//!
//!     fn recompute(
//!         &mut self,
//!         _context: &mut Context<'_>,
//!         _inputs: &[&Dataset],
//!     ) -> Result<Vec<Dataset>, NodeError> {
//!         Ok(Vec::new())
//!     }
//! }
//!
//! /// Builds the node from its settings, which this plugin has none of.
//! fn nothing(_settings: &Settings) -> Result<Recomputed<Nothing>, String> {
//!     Ok(Recomputed::new(Nothing))
//! }
//!
//! achart_sdk::compute_plugin!(nothing);
//! ```
//!
//! Build the plugin as a `cdylib` for `wasm32-unknown-unknown`. The exports exist only there,
//! so the plugin's own tests run natively and can drive it through [`ComputePlugin`], which
//! answers requests the way the exports do.
//!
//! The SDK keeps a copy of each input by applying the changes the host sends, so the node gets
//! the whole dataset with each update, as it would in a graph. [`Recomputed`] turns a function
//! from whole inputs to whole outputs into a node, for a plugin that doesn't want to handle
//! changes (DESIGN §6.3).
//!
//! [`Recomputed`]: achart_core::Recomputed

#![cfg_attr(
    target_arch = "wasm32",
    expect(
        unsafe_code,
        reason = "the exports read and write the buffers the host hands over by pointer"
    )
)]

mod compute;
#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
pub mod export;

pub use achart_abi::{Setting, SettingError, Settings};
pub use compute::ComputePlugin;

/// The engine's core, which a plugin builds its nodes from.
pub use achart_core as core;

/// Exports a compute plugin whose node `make` builds from its settings.
///
/// `make` is a function `fn(&Settings) -> Result<N, String>`, where `N` is a
/// [`Node`](achart_core::Node). The plugin calls it when the host sets it up, with the
/// [`Settings`] from Init (ADR 0008). An error refuses the settings, and so do settings that
/// don't decode.
///
/// The macro defines the ABI's `alloc`, `free` and `call` exports when the target is wasm32,
/// and nothing otherwise. Use it once per plugin.
#[macro_export]
macro_rules! compute_plugin {
    ($make:path) => {
        // Elsewhere only the plugin's tests would use `make`, so this keeps it from looking
        // unused.
        #[cfg(not(target_arch = "wasm32"))]
        const _: () = {
            let _ = $make;
        };

        #[cfg(target_arch = "wasm32")]
        const _: () = {
            fn make_plugin() -> $crate::ComputePlugin {
                $crate::ComputePlugin::new($make)
            }

            #[unsafe(no_mangle)]
            extern "C" fn alloc(len: u32) -> u32 {
                $crate::export::alloc(len)
            }

            #[unsafe(no_mangle)]
            unsafe extern "C" fn free(ptr: u32, len: u32) {
                // SAFETY: the host frees only buffers that `alloc` gave it, once.
                unsafe { $crate::export::free(ptr, len) }
            }

            #[unsafe(no_mangle)]
            unsafe extern "C" fn call(ptr: u32, len: u32) -> u64 {
                // SAFETY: the host hands over a request it wrote into a buffer from `alloc`.
                unsafe { $crate::export::call(ptr, len, make_plugin) }
            }
        };
    };
}
