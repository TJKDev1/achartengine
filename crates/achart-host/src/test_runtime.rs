//! A [`Runtime`] without WASM, for testing the host. Its plugin is a few Rust functions over a
//! byte vector, standing in for the exports a real plugin has.

use alloc::collections::VecDeque;
use alloc::string::ToString;
use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use crate::{HostCall, Limits, Plugin, PluginError, Region, Runtime};

/// Plugin memory size: two WASM pages, so a host call longer than
/// [`MAX_HOST_CALL_BYTES`](crate::MAX_HOST_CALL_BYTES) can still lie inside it.
const MEMORY_BYTES: u32 = 2 * 64 * 1024;

pub(crate) struct TestRuntime;

impl Runtime for TestRuntime {
    type Module = ();
    type Plugin<H: HostCall + 'static> = TestPlugin<H>;

    fn load(&self, _wasm: &[u8]) -> Result<(), PluginError> {
        Ok(())
    }

    fn instantiate<H: HostCall + 'static>(
        &self,
        _module: &(),
        limits: Limits,
        host: H,
    ) -> Result<TestPlugin<H>, PluginError> {
        let initial = limits.memory_bytes.min(MEMORY_BYTES as usize);
        Ok(TestPlugin {
            memory: vec![0; initial],
            memory_limit: limits.memory_bytes,
            next_free: 8,
            freed: Vec::new(),
            memory_full: false,
            memory_refused: false,
            largest_read: 0,
            requests: Vec::new(),
            responses: VecDeque::new(),
            host_calls: VecDeque::new(),
            host_answers: Vec::new(),
            fuel: limits.fuel,
            deadline: limits.deadline_ticks,
            host: Some(host),
        })
    }
}

/// Exports `alloc`, `free`, `ask_host` and `call`. `ask_host` passes its `(ptr, len)` to
/// `host_call` and returns the answer. `call` records its request and answers with the next of
/// `responses`, after the host calls queued in `host_calls` for it, if any. Each call costs
/// one fuel.
#[derive(Debug)]
pub(crate) struct TestPlugin<H> {
    memory: Vec<u8>,
    /// Maximum bytes `alloc` may grow `memory` to, taken from [`Limits::memory_bytes`].
    pub(crate) memory_limit: usize,
    /// Bump allocator: `alloc` hands out memory from here, and `free` only records the region.
    next_free: u32,
    pub(crate) freed: Vec<Region>,
    /// Makes `alloc` return 0, as a plugin out of memory does.
    pub(crate) memory_full: bool,
    /// Whether the latest `alloc` returned 0 because of the memory limit or `memory_full`.
    memory_refused: bool,
    /// Length of the largest buffer a `read` was asked to fill.
    pub(crate) largest_read: usize,
    /// The requests `call` got, oldest first.
    pub(crate) requests: Vec<Vec<u8>>,
    /// What `call` answers, in order. It traps once they run out.
    pub(crate) responses: VecDeque<Vec<u8>>,
    /// The host calls each `call` makes before it answers, in order: the first list for the
    /// first `call`, and so on. A `call` past the end makes none.
    pub(crate) host_calls: VecDeque<Vec<Vec<u8>>>,
    /// The host's answers to those calls, oldest first.
    pub(crate) host_answers: Vec<Vec<u8>>,
    fuel: u64,
    /// The deadline of each call. A deadline of 0 ticks stops every `call` before it answers,
    /// as a real backend's would stop a call that takes any time at all.
    pub(crate) deadline: Option<u64>,
    /// Taken out while `host_call` runs, so the host can be given `&mut self` as the plugin.
    host: Option<H>,
}

impl TestPlugin<RefuseHostCalls> {
    pub(crate) fn new() -> Self {
        let limits = Limits {
            fuel: 100,
            memory_bytes: MEMORY_BYTES as usize,
            deadline_ticks: None,
        };
        TestRuntime
            .instantiate(&(), limits, RefuseHostCalls)
            .expect("the test runtime always instantiates")
    }
}

impl<H: HostCall> TestPlugin<H> {
    pub(crate) fn host(&self) -> Option<&H> {
        self.host.as_ref()
    }

    fn alloc(&mut self, len: u32) -> u32 {
        let Some(end) = self.next_free.checked_add(len) else {
            return 0;
        };
        let end_usize = end as usize;
        self.memory_refused = self.memory_full || end_usize > self.memory_limit;
        if self.memory_refused {
            return 0;
        }
        if end_usize > self.memory.len() {
            self.memory.resize(end_usize, 0);
        }
        let ptr = self.next_free;
        self.next_free = end;
        ptr
    }

    fn ask_host(&mut self, ptr: u32, len: u32) -> Result<u64, PluginError> {
        let mut host = self
            .host
            .take()
            .ok_or_else(|| PluginError::Trap("`host_call` re-entered".into()))?;
        let answer = host.host_call(self, ptr, len);
        self.host = Some(host);
        answer
    }

    fn answer(&mut self, ptr: u32, len: u32) -> Result<u64, PluginError> {
        let range = self.range(ptr, len as usize)?;
        self.requests.push(self.memory[range].to_vec());
        for call in self.host_calls.pop_front().unwrap_or_default() {
            let region = self.place(&call)?;
            let answer = Region::unpack(self.ask_host(region.ptr, region.len)?);
            let range = self.range(answer.ptr, answer.len as usize)?;
            self.host_answers.push(self.memory[range].to_vec());
        }
        if self.deadline == Some(0) {
            return Err(PluginError::DeadlineExceeded);
        }
        let response = self
            .responses
            .pop_front()
            .ok_or_else(|| PluginError::Trap("no response left".into()))?;
        Ok(self.place(&response)?.pack())
    }

    /// Copies `bytes` into memory from `alloc`.
    fn place(&mut self, bytes: &[u8]) -> Result<Region, PluginError> {
        let len =
            u32::try_from(bytes.len()).map_err(|error| PluginError::Abi(error.to_string()))?;
        let ptr = self.alloc(len);
        self.write(ptr, bytes)?;
        Ok(Region { ptr, len })
    }

    fn range(&self, ptr: u32, len: usize) -> Result<Range<usize>, PluginError> {
        let start = ptr as usize;
        start
            .checked_add(len)
            .filter(|end| *end <= self.memory.len())
            .map(|end| start..end)
            .ok_or(PluginError::OutOfBounds { ptr, len })
    }
}

impl<H: HostCall> Plugin for TestPlugin<H> {
    fn call(&mut self, name: &str, args: &[u64]) -> Result<Vec<u64>, PluginError> {
        self.fuel = self.fuel.checked_sub(1).ok_or(PluginError::OutOfFuel)?;
        let no_such_export = || PluginError::NoSuchExport(name.into());
        let args: Vec<u32> = args
            .iter()
            .map(|arg| u32::try_from(*arg).map_err(|_overflow| no_such_export()))
            .collect::<Result<_, _>>()?;
        match (name, args.as_slice()) {
            ("alloc", [len]) => Ok(vec![u64::from(self.alloc(*len))]),
            ("free", [ptr, len]) => {
                self.freed.push(Region {
                    ptr: *ptr,
                    len: *len,
                });
                Ok(Vec::new())
            }
            ("ask_host", [ptr, len]) => Ok(vec![self.ask_host(*ptr, *len)?]),
            ("call", [ptr, len]) => Ok(vec![self.answer(*ptr, *len)?]),
            _ => Err(no_such_export()),
        }
    }

    fn read(&mut self, ptr: u32, buffer: &mut [u8]) -> Result<(), PluginError> {
        self.largest_read = self.largest_read.max(buffer.len());
        let range = self.range(ptr, buffer.len())?;
        buffer.copy_from_slice(&self.memory[range]);
        Ok(())
    }

    fn write(&mut self, ptr: u32, bytes: &[u8]) -> Result<(), PluginError> {
        let range = self.range(ptr, bytes.len())?;
        self.memory[range].copy_from_slice(bytes);
        Ok(())
    }

    fn set_fuel(&mut self, fuel: u64) -> Result<(), PluginError> {
        self.fuel = fuel;
        Ok(())
    }

    fn memory_refused(&self) -> bool {
        self.memory_refused
    }

    fn fuel(&self) -> Result<u64, PluginError> {
        Ok(self.fuel)
    }

    fn set_deadline(&mut self, ticks: Option<u64>) -> Result<Option<u64>, PluginError> {
        Ok(core::mem::replace(&mut self.deadline, ticks))
    }
}

/// A host that refuses every `host_call`.
#[derive(Debug)]
pub(crate) struct RefuseHostCalls;

impl HostCall for RefuseHostCalls {
    fn host_call(
        &mut self,
        _plugin: &mut dyn Plugin,
        _ptr: u32,
        _len: u32,
    ) -> Result<u64, PluginError> {
        Err(PluginError::Trap("host refused the call".into()))
    }
}
