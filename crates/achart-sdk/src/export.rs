//! What [`compute_plugin!`](crate::compute_plugin), [`tool_plugin!`](crate::tool_plugin),
//! [`series_plugin!`](crate::series_plugin), [`panel_plugin!`](crate::panel_plugin) and
//! [`shell_plugin!`](crate::shell_plugin) export: `alloc`, `free` and `call` (ADR 0001).
//! The macros define the exported functions in the plugin, and they call these.
//!
//! The plugin's one import, `achart::host_call`, is here too, behind [`call_host`].

use std::alloc::{Layout, alloc as allocate, dealloc};
use std::cell::RefCell;
use std::ptr;
use std::slice;

use achart_abi::{ErrorKind, HostError};
use achart_series::Series;
use achart_tools::Tool;

use crate::{ComputePlugin, PanelPlugin, SeriesInputs, ShellPlugin};

thread_local! {
    /// wasm32 without threads has one thread, so this is the plugin's only state. The first
    /// `call` creates it.
    static PLUGIN: RefCell<Option<ComputePlugin>> = const { RefCell::new(None) };

    /// A panel plugin's state, which the first `call` creates.
    static PANEL: RefCell<Option<PanelPlugin>> = const { RefCell::new(None) };

    /// A shell plugin's state, which the first `call` creates.
    static SHELL: RefCell<Option<ShellPlugin>> = const { RefCell::new(None) };

    /// A series plugin's copies of its inputs, its only state.
    static SERIES_INPUTS: RefCell<SeriesInputs> = RefCell::new(SeriesInputs::new());
}

/// Returns a buffer of `len` bytes, or 0 if memory is exhausted.
///
/// Messages are read byte by byte, so buffers need no alignment.
#[must_use]
pub fn alloc(len: u32) -> u32 {
    let Some(layout) = layout(len) else {
        return 0;
    };
    // SAFETY: `layout` has a size of at least 1.
    let buffer = unsafe { allocate(layout) };
    // wasm32 pointers are plain `u32` addresses in the plugin's memory.
    u32::try_from(buffer.expose_provenance()).unwrap_or(0)
}

/// Frees a buffer from [`alloc`] or a response returned by `call*`. Does nothing for 0, the
/// pointer of a failed allocation.
///
/// # Safety
///
/// `ptr` and `len` come from one earlier [`alloc`] call or from `into_owned_buffer` (both use
/// layout `(len.max(1), 1)`), and the buffer isn't freed yet.
pub unsafe fn free(ptr: u32, len: u32) {
    if ptr == 0 {
        return;
    }
    let Some(layout) = layout(len) else {
        return;
    };
    // SAFETY: the caller passes a pointer and length from `alloc` or `into_owned_buffer`,
    // which both allocate with this `(len.max(1), 1)` layout.
    unsafe { dealloc(ptr::with_exposed_provenance_mut(ptr as usize), layout) }
}

/// Answers the request in `len` bytes at `ptr`, frees the request, and returns the response's
/// buffer as `ptr << 32 | len`. The host frees the response. The first call creates the plugin
/// with `make_plugin`.
///
/// # Safety
///
/// The host wrote the request into a buffer from `alloc(len)` and hands it over.
pub unsafe fn call(ptr: u32, len: u32, make_plugin: fn() -> ComputePlugin) -> u64 {
    let answer = |request: &[u8]| {
        PLUGIN.with_borrow_mut(|plugin| plugin.get_or_insert_with(make_plugin).answer(request))
    };
    // SAFETY: the caller's promise, passed on.
    unsafe { answer_with(ptr, len, answer) }
}

/// [`call`] for a panel plugin, which the first call creates with `make_plugin`.
///
/// # Safety
///
/// As for [`call`].
pub unsafe fn call_panel(ptr: u32, len: u32, make_plugin: fn() -> PanelPlugin) -> u64 {
    let answer = |request: &[u8]| {
        PANEL.with_borrow_mut(|plugin| plugin.get_or_insert_with(make_plugin).answer(request))
    };
    // SAFETY: the caller's promise, passed on.
    unsafe { answer_with(ptr, len, answer) }
}

/// [`call`] for a shell plugin, which the first call creates with `make_plugin`.
///
/// # Safety
///
/// As for [`call`].
pub unsafe fn call_shell(ptr: u32, len: u32, make_plugin: fn() -> ShellPlugin) -> u64 {
    let answer = |request: &[u8]| {
        SHELL.with_borrow_mut(|plugin| plugin.get_or_insert_with(make_plugin).answer(request))
    };
    // SAFETY: the caller's promise, passed on.
    unsafe { answer_with(ptr, len, answer) }
}

/// [`call`] for a tool plugin, which `tool` answers. A tool keeps nothing between calls, so
/// there is no plugin to create.
///
/// # Safety
///
/// As for [`call`].
pub unsafe fn call_tool(ptr: u32, len: u32, tool: &dyn Tool) -> u64 {
    // SAFETY: the caller's promise, passed on.
    unsafe { answer_with(ptr, len, |request| crate::answer_tool(tool, request)) }
}

/// [`call`] for a series plugin, which `series` answers with the plugin's copies of its inputs.
///
/// # Safety
///
/// As for [`call`].
pub unsafe fn call_series(ptr: u32, len: u32, series: &dyn Series) -> u64 {
    let answer = |request: &[u8]| {
        SERIES_INPUTS.with_borrow_mut(|inputs| crate::answer_series(series, inputs, request))
    };
    // SAFETY: the caller's promise, passed on.
    unsafe { answer_with(ptr, len, answer) }
}

/// Answers the request in `len` bytes at `ptr` with `answer`, frees the request, and returns
/// the response's buffer as `ptr << 32 | len`.
///
/// # Safety
///
/// As for [`call`].
unsafe fn answer_with(ptr: u32, len: u32, answer: impl FnOnce(&[u8]) -> Vec<u8>) -> u64 {
    // SAFETY: the host wrote `len` bytes at `ptr`, in a buffer `alloc` returned.
    let request =
        unsafe { slice::from_raw_parts(ptr::with_exposed_provenance(ptr as usize), len as usize) };
    let response = answer(request);
    // SAFETY: the buffer came from `alloc(len)`, and `request` isn't used after this.
    unsafe {
        free(ptr, len);
    }
    into_owned_buffer(response)
}

#[link(wasm_import_module = "achart")]
unsafe extern "C" {
    /// Answers the host call in `len` bytes at `ptr`, in a buffer from [`alloc`], which the
    /// host frees. Returns the answer's buffer as `ptr << 32 | len`, which the plugin frees.
    fn host_call(ptr: u32, len: u32) -> u64;
}

/// Sends a host call and returns the host's answer, or an error if memory is exhausted or the host
/// gave no answer.
pub(crate) fn call_host(request: &[u8]) -> Result<Vec<u8>, HostError> {
    let request = into_buffer(request);
    if request == 0 {
        return Err(HostError {
            kind: ErrorKind::Failed,
            message: "the plugin had no memory left for the host call, or the host gave no answer"
                .into(),
        });
    }
    let (ptr, len) = unpack(request);
    // SAFETY: the request is in a buffer from `alloc`, which the host takes over and frees.
    let answer = unsafe { host_call(ptr, len) };
    let (ptr, len) = unpack(answer);
    // A host answers in a buffer from `alloc`, and 0 is never one. Reading at 0 would be
    // undefined behaviour, so a host that broke the ABI gets no answer read.
    if ptr == 0 {
        return Err(HostError {
            kind: ErrorKind::Failed,
            message: "the plugin had no memory left for the host call, or the host gave no answer"
                .into(),
        });
    }
    // SAFETY: the host wrote its answer, `len` bytes at `ptr`, into a buffer from `alloc`.
    let bytes =
        unsafe { slice::from_raw_parts(ptr::with_exposed_provenance(ptr as usize), len as usize) };
    let answer = bytes.to_vec();
    // SAFETY: the buffer came from `alloc(len)`, and `bytes` isn't used after this.
    unsafe {
        free(ptr, len);
    }
    Ok(answer)
}

/// Splits `ptr << 32 | len` into its halves.
fn unpack(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, (packed & 0xffff_ffff) as u32)
}

/// Hands `bytes`'s heap buffer to the host as `ptr << 32 | len` without copying when its
/// capacity already matches its length.
fn into_owned_buffer(bytes: Vec<u8>) -> u64 {
    let Ok(len) = u32::try_from(bytes.len()) else {
        return 0;
    };
    if len == 0 {
        return into_buffer(&[]);
    }
    // `Box<[u8]>` allocates with layout `(len, 1)`, matching what `free(ptr, len)` deallocates.
    // When `bytes` was sized to its exact length, `into_boxed_slice` reuses the allocation in place.
    let raw = Box::into_raw(bytes.into_boxed_slice()).cast::<u8>();
    let Ok(ptr) = u32::try_from(raw.expose_provenance()) else {
        if let Some(layout) = layout(len) {
            // SAFETY: `raw` came from `Box::into_raw` on a non-empty `[u8]` of `len` bytes.
            unsafe {
                dealloc(raw, layout);
            }
        }
        return 0;
    };
    (u64::from(ptr) << 32) | u64::from(len)
}

/// Copies `bytes` into a new buffer from [`alloc`] and returns it packed as `ptr << 32 | len`.
/// Returns 0 if memory is exhausted, and the host then fails to decode the empty response.
fn into_buffer(bytes: &[u8]) -> u64 {
    let Ok(len) = u32::try_from(bytes.len()) else {
        return 0;
    };
    let ptr = alloc(len);
    if ptr == 0 {
        return 0;
    }
    // SAFETY: `alloc` just returned room for `len` bytes, which `bytes` can't overlap.
    unsafe {
        ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            ptr::with_exposed_provenance_mut(ptr as usize),
            bytes.len(),
        );
    }
    (u64::from(ptr) << 32) | u64::from(len)
}

/// The layout of a buffer of `len` bytes. Zero-sized allocations aren't allowed, so it covers
/// at least one byte.
fn layout(len: u32) -> Option<Layout> {
    Layout::from_size_align(len.max(1) as usize, 1).ok()
}
