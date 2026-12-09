//! Rust SDK for AChartEngine plugins.
//!
//! A plugin is a WASM module that speaks the plugin ABI (ADR 0001). With this crate, a compute
//! plugin is an ordinary [`Node`](achart_core::Node) and a function that builds it from the
//! node's settings. [`compute_plugin!`] exports that function to the host, with the plugin's id
//! and the permissions it asks for:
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
//! achart_sdk::compute_plugin!(nothing, id = "example.nothing");
//! ```
//!
//! A sink, whose node has inputs and no outputs, is exported the same way with [`sink_plugin!`]
//! (ADR 0029).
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
//! The node's [`outputs`](achart_core::Node::outputs) are the least it promises. When the graph
//! derives its output schemas from the schemas feeding its inputs, the SDK answers from the
//! node's [`outputs_for`](achart_core::Node::outputs_for), so a node that passes extra columns
//! through can list them. The host keeps the tags of the declared outputs (ADR 0043).
//!
//! The [`host`] module calls the host as ordinary functions, such as [`host::log`], which adds
//! a line to the node's log, and [`host::storage`], the plugin's private key-value store.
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
pub mod host;

pub use achart_abi::manifest::Orders;
/// A permission a plugin asks for in [`compute_plugin!`]. The host reads it back as
/// `achart_host::manifest::Permission`, which owns its strings.
pub use achart_abi::manifest::StaticPermission as Permission;
pub use achart_abi::{Setting, SettingError, Settings};
pub use compute::ComputePlugin;

/// The engine's core, which a plugin builds its nodes from.
pub use achart_core as core;

/// Items that [`compute_plugin!`]'s expansion uses. They aren't part of the SDK's API: a
/// plugin declares its manifest through the macro, not with these types.
#[doc(hidden)]
pub mod __private {
    pub use achart_abi::manifest::{Role, StaticManifest};
}

/// Exports a compute plugin and writes its manifest. `make` builds the plugin's node from its
/// settings.
///
/// `make` is a function `fn(&Settings) -> Result<N, String>`, where `N` is a
/// [`Node`](achart_core::Node). The plugin calls it when the host sets it up, with the
/// [`Settings`] from Init (ADR 0008). An error refuses the settings, and so do settings that
/// don't decode.
///
/// `id` is the plugin's id, 1 to 64 bytes of `a-z`, `0-9`, `.`, `-` and `_`, such as
/// `"achart.sma"`. `permissions`, which may be left out, lists the [`Permission`]s the plugin
/// asks for, each kind once:
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// achart_sdk::compute_plugin!(quotes, id = "example.quotes", permissions = [
///     achart_sdk::Permission::Net(&["api.example.com"]),
///     achart_sdk::Permission::Storage,
/// ]);
/// ```
///
/// The macro writes the manifest, with the version from the crate's `Cargo.toml`, into the
/// module's `achart.manifest` section, where the host reads it before running the plugin
/// (ADR 0012). An id outside that format, or a kind of permission listed twice, doesn't
/// compile:
///
/// ```compile_fail
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Quotes;
/// # impl Recompute for Quotes {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn quotes(_: &Settings) -> Result<Recomputed<Quotes>, String> {
/// #     Ok(Recomputed::new(Quotes))
/// # }
/// achart_sdk::compute_plugin!(quotes, id = "Example Quotes");
/// ```
///
/// The macro defines the section and the ABI's `alloc`, `free` and `call` exports when the
/// target is wasm32, and checks the manifest on every target. Use it once per plugin.
#[macro_export]
macro_rules! compute_plugin {
    (
        $make:path,
        id = $id:literal
        $(, permissions = [$($permission:expr),* $(,)?])?
        $(,)?
    ) => {
        $crate::__export_plugin!(Compute, $make, $id, [$($($permission),*)?]);
    };
}

/// Exports a sink plugin and writes its manifest, as [`compute_plugin!`] does for a compute
/// plugin. A sink sends things out of the app, such as an alert, and its node has inputs and
/// no outputs: the host refuses one that declares outputs (ADR 0029).
///
/// ```
/// # use achart_sdk::Settings;
/// # use achart_sdk::core::{Context, Dataset, NodeError, Recompute, Recomputed, Schema};
/// # #[derive(Debug)]
/// # struct Notify;
/// # impl Recompute for Notify {
/// #     fn inputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn outputs(&self) -> Vec<Schema> { Vec::new() }
/// #     fn recompute(&mut self, _: &mut Context<'_>, _: &[&Dataset]) -> Result<Vec<Dataset>, NodeError> {
/// #         Ok(Vec::new())
/// #     }
/// # }
/// # fn notify(_: &Settings) -> Result<Recomputed<Notify>, String> {
/// #     Ok(Recomputed::new(Notify))
/// # }
/// achart_sdk::sink_plugin!(notify, id = "example.notify", permissions = [
///     achart_sdk::Permission::UserHosts,
///     achart_sdk::Permission::Bus { publish: &["alert"], subscribe: &[] },
/// ]);
/// ```
#[macro_export]
macro_rules! sink_plugin {
    (
        $make:path,
        id = $id:literal
        $(, permissions = [$($permission:expr),* $(,)?])?
        $(,)?
    ) => {
        $crate::__export_plugin!(Sink, $make, $id, [$($($permission),*)?]);
    };
}

/// What [`compute_plugin!`] and [`sink_plugin!`] expand to, with the plugin's role.
#[doc(hidden)]
#[macro_export]
macro_rules! __export_plugin {
    ($role:ident, $make:path, $id:literal, [$($permission:expr),*]) => {
        const _: () = {
            const MANIFEST: $crate::__private::StaticManifest = $crate::__private::StaticManifest {
                id: $id,
                version: env!("CARGO_PKG_VERSION"),
                roles: &[$crate::__private::Role::$role],
                permissions: &[$($permission),*],
            };

            // Checked on every target, so a plugin's native build refuses a bad manifest too.
            const _: () = if let Err(message) = MANIFEST.check() {
                panic!("{}", message)
            };

            #[cfg(target_arch = "wasm32")]
            #[unsafe(link_section = "achart.manifest")]
            #[used]
            static SECTION: [u8; MANIFEST.encoded_len()] = match MANIFEST.encode() {
                Ok(bytes) => bytes,
                Err(message) => panic!("{}", message),
            };
        };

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
