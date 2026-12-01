//! The exports the host calls: `alloc`, `free` and `call` (ADR 0001).

use std::alloc::{Layout, alloc as allocate, dealloc};
use std::cell::RefCell;
use std::ptr;
use std::slice;

use crate::SmaPlugin;

thread_local! {
    /// wasm32 without threads has one thread, so this is the plugin's only state.
    static PLUGIN: RefCell<SmaPlugin> = RefCell::default();
}

/// Returns a buffer of `len` bytes, or 0 if memory is exhausted.
///
/// Messages are read byte by byte, so buffers need no alignment.
#[unsafe(no_mangle)]
pub(crate) extern "C" fn alloc(len: u32) -> u32 {
    let Some(layout) = layout(len) else {
        return 0;
    };
    // SAFETY: `layout` has a size of at least 1.
    let buffer = unsafe { allocate(layout) };
    // wasm32 pointers are plain `u32` addresses in the plugin's memory.
    u32::try_from(buffer.expose_provenance()).unwrap_or(0)
}

/// Frees a buffer from [`alloc`]. Does nothing for 0, the pointer of a failed `alloc`.
///
/// # Safety
///
/// `ptr` and `len` come from one earlier `alloc` call, and the buffer isn't freed yet.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn free(ptr: u32, len: u32) {
    if ptr == 0 {
        return;
    }
    let Some(layout) = layout(len) else {
        return;
    };
    // SAFETY: the caller passes a pointer and length from `alloc`, which used this layout.
    unsafe { dealloc(ptr::with_exposed_provenance_mut(ptr as usize), layout) }
}

/// Answers the request in `len` bytes at `ptr`, frees it, and returns the response's buffer
/// as `ptr << 32 | len`. The host frees the response.
///
/// # Safety
///
/// The host wrote the request into a buffer from `alloc(len)` and hands it over.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn call(ptr: u32, len: u32) -> u64 {
    // SAFETY: the host wrote `len` bytes at `ptr`, in a buffer `alloc` returned.
    let request =
        unsafe { slice::from_raw_parts(ptr::with_exposed_provenance(ptr as usize), len as usize) };
    let response = PLUGIN.with_borrow_mut(|plugin| plugin.answer_bytes(request));
    // SAFETY: the buffer came from `alloc(len)`, and `request` isn't used after this.
    unsafe {
        free(ptr, len);
    }
    into_buffer(&response)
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
