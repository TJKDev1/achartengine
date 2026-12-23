use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use achart_host::{
    DEFAULT_SERIES_MEMORY_BYTES, HostCall, Limits, Plugin, PluginError, PluginSeries, Region,
    Runtime, SeriesCallError, copy_in, copy_out,
};

use wasmtime::{ResourceLimiter as _, StoreLimitsBuilder};

use crate::{TABLE_ELEMENTS, WasmtimePlugin, WasmtimeRuntime, WatchedLimits, no_memory};

/// A plugin with a bump allocator, an export that forwards to `host_call`, one that loops
/// forever, and ones that grow its memory and its table.
const PLUGIN: &str = r#"
(module
  (import "achart" "host_call" (func $host_call (param i32 i32) (result i64)))
  (memory (export "memory") 1)
  (global $next (mut i32) (i32.const 8))
  (func (export "alloc") (param $len i32) (result i32)
    (local $ptr i32)
    (local.set $ptr (global.get $next))
    (global.set $next (i32.add (global.get $next) (local.get $len)))
    (local.get $ptr))
  (func (export "free") (param i32 i32))
  (func (export "ask_host") (param i32 i32) (result i64)
    (call $host_call (local.get 0) (local.get 1)))
  (func (export "spin") (loop $forever (br $forever)))
  (func (export "grow") (param $pages i32) (result i32)
    (memory.grow (local.get $pages)))
  (table 0 funcref)
  (func (export "grow_table") (param $elements i32) (result i32)
    (table.grow (ref.null func) (local.get $elements))))
"#;

const PAGE: usize = 64 * 1024;

/// Answers each request with the request reversed, and logs the requests. `achart-host` has the
/// same host and test against its test runtime; this copy runs them on real WASM.
struct Reverse {
    requests: Rc<RefCell<Vec<Vec<u8>>>>,
}

impl HostCall for Reverse {
    fn host_call(
        &mut self,
        plugin: &mut dyn Plugin,
        ptr: u32,
        len: u32,
    ) -> Result<u64, PluginError> {
        let request = copy_out(plugin, Region { ptr, len })?;
        let reply: Vec<u8> = request.iter().rev().copied().collect();
        self.requests.borrow_mut().push(request);
        Ok(copy_in(plugin, &reply)?.pack())
    }
}

fn limits() -> Limits {
    Limits {
        fuel: 1_000_000,
        memory_bytes: 2 * PAGE,
        deadline_ticks: None,
    }
}

fn instantiate(runtime: &WasmtimeRuntime, limits: Limits) -> WasmtimePlugin<Reverse> {
    let module = runtime.load(PLUGIN.as_bytes()).unwrap();
    let host = Reverse {
        requests: Rc::default(),
    };
    runtime.instantiate(&module, limits, host).unwrap()
}

#[test]
fn host_call_can_allocate_its_answer_in_the_plugin() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let module = runtime.load(PLUGIN.as_bytes()).unwrap();
    let requests = Rc::default();
    let host = Reverse {
        requests: Rc::clone(&requests),
    };
    let mut plugin = runtime.instantiate(&module, limits(), host).unwrap();

    let request = copy_in(&mut plugin, b"abc").unwrap();
    let results = plugin
        .call("ask_host", &[request.ptr.into(), request.len.into()])
        .unwrap();
    let [answer] = results[..] else {
        panic!("`ask_host` returns one value, got {results:?}");
    };
    let answer = Region::unpack(answer);
    assert_eq!(
        answer.ptr,
        request.ptr + request.len,
        "the host placed its answer with the plugin's bump allocator"
    );
    let reply = copy_out(&mut plugin, answer).unwrap();
    assert_eq!(reply, b"cba", "the host's answer reaches the plugin");
    assert_eq!(
        *requests.borrow(),
        [b"abc"],
        "the host saw the request once"
    );
}

#[test]
fn a_host_call_error_comes_back_unchanged() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let mut plugin = instantiate(&runtime, limits());
    // The host's `copy_out` reads past the end of memory, and the call reports its error.
    let ptr = u32::try_from(PAGE).unwrap();
    assert_eq!(
        plugin.call("ask_host", &[ptr.into(), 1]),
        Err(PluginError::OutOfBounds { ptr, len: 1 }),
        "the host's own error, not a generic trap"
    );
}

#[test]
fn fuel_stops_an_infinite_loop_and_can_be_refilled() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let mut plugin = instantiate(&runtime, limits());
    assert_eq!(
        plugin.call("spin", &[]),
        Err(PluginError::OutOfFuel),
        "the loop runs until fuel is gone"
    );
    assert_eq!(plugin.fuel(), Ok(0), "no fuel is left");
    plugin.set_fuel(1_000).unwrap();
    assert!(
        plugin.call("alloc", &[8]).is_ok(),
        "the plugin works again with new fuel"
    );
    let left = plugin.fuel().unwrap();
    assert!(
        0 < left && left < 1_000,
        "the call used some of the new fuel, not all, got {left}"
    );
}

/// Refuels the plugin from inside `host_call` and answers with the fuel it then has.
struct Refuel;

impl HostCall for Refuel {
    fn host_call(
        &mut self,
        plugin: &mut dyn Plugin,
        _ptr: u32,
        _len: u32,
    ) -> Result<u64, PluginError> {
        plugin.set_fuel(500)?;
        plugin.fuel()
    }
}

#[test]
fn host_call_can_read_and_set_fuel() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let module = runtime.load(PLUGIN.as_bytes()).unwrap();
    let mut plugin = runtime.instantiate(&module, limits(), Refuel).unwrap();
    assert_eq!(
        plugin.call("ask_host", &[0, 0]),
        Ok(vec![500]),
        "the host sees the fuel it set"
    );
}

/// A host for plugins that never call `host_call`.
struct Unused;

impl HostCall for Unused {
    fn host_call(&mut self, _: &mut dyn Plugin, _: u32, _: u32) -> Result<u64, PluginError> {
        Err(PluginError::Trap("`host_call` isn't expected here".into()))
    }
}

#[test]
fn a_trapping_start_function_fails_instantiation() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let module = runtime
        .load(b"(module (memory (export \"memory\") 1) (func $start unreachable) (start $start))")
        .unwrap();
    assert!(
        matches!(
            runtime.instantiate(&module, limits(), Unused),
            Err(PluginError::Trap(_))
        ),
        "the module is valid; running it failed"
    );
}

#[test]
fn the_deadline_stops_an_infinite_loop() {
    let runtime = WasmtimeRuntime::new().unwrap();
    // Enough fuel to outlast the deadline by far, but finite: without ticks the call ends
    // with `OutOfFuel` instead of hanging the test.
    let mut plugin = instantiate(
        &runtime,
        Limits {
            fuel: 1 << 32,
            deadline_ticks: Some(1),
            ..limits()
        },
    );
    let ticker = runtime.ticker();
    // Tick in a loop: each call restarts its deadline, so ticks sent before the call don't count.
    let done = Arc::new(AtomicBool::new(false));
    let ticking = std::thread::spawn({
        let done = Arc::clone(&done);
        move || {
            while !done.load(Ordering::Relaxed) {
                ticker.tick();
                std::hint::spin_loop();
            }
        }
    });
    let result = plugin.call("spin", &[]);
    done.store(true, Ordering::Relaxed);
    ticking.join().unwrap();
    assert_eq!(
        result,
        Err(PluginError::DeadlineExceeded),
        "ticks stop the loop"
    );
}

/// Runs `spin` on `plugin` while another thread ticks `runtime`'s epoch.
fn spin_while_ticking(
    runtime: &WasmtimeRuntime,
    plugin: &mut WasmtimePlugin<Reverse>,
) -> Result<Vec<u64>, PluginError> {
    let ticker = runtime.ticker();
    let done = Arc::new(AtomicBool::new(false));
    let ticking = std::thread::spawn({
        let done = Arc::clone(&done);
        move || {
            while !done.load(Ordering::Relaxed) {
                ticker.tick();
                std::hint::spin_loop();
            }
        }
    });
    let result = plugin.call("spin", &[]);
    done.store(true, Ordering::Relaxed);
    ticking.join().unwrap();
    result
}

#[test]
fn a_deadline_set_later_stops_the_next_calls() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let mut plugin = instantiate(
        &runtime,
        Limits {
            fuel: 1 << 32,
            ..limits()
        },
    );
    assert_eq!(plugin.set_deadline(Some(1)), Ok(None), "it had none");
    assert_eq!(
        spin_while_ticking(&runtime, &mut plugin),
        Err(PluginError::DeadlineExceeded)
    );
}

#[test]
fn a_deadline_taken_away_no_longer_stops_a_call() {
    let runtime = WasmtimeRuntime::new().unwrap();
    // Little enough fuel that the loop runs out of it soon without a deadline.
    let mut plugin = instantiate(
        &runtime,
        Limits {
            fuel: 1 << 24,
            deadline_ticks: Some(1),
            ..limits()
        },
    );
    assert_eq!(plugin.set_deadline(None), Ok(Some(1)), "it had one tick");
    assert_eq!(
        spin_while_ticking(&runtime, &mut plugin),
        Err(PluginError::OutOfFuel)
    );
}

#[test]
fn the_deadline_counts_from_the_start_of_each_call() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let mut plugin = instantiate(
        &runtime,
        Limits {
            deadline_ticks: Some(5),
            ..limits()
        },
    );
    for _ in 0..100 {
        runtime.ticker().tick();
    }
    assert!(
        plugin.call("alloc", &[8]).is_ok(),
        "ticks between calls don't use up the next call's deadline"
    );
}

#[test]
fn without_a_deadline_ticks_never_stop_a_call() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let mut plugin = instantiate(&runtime, limits());
    for _ in 0..100 {
        runtime.ticker().tick();
    }
    assert!(
        plugin.call("alloc", &[8]).is_ok(),
        "`None` means no deadline"
    );
}

#[test]
fn growing_past_the_memory_cap_fails_inside_the_plugin() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let mut plugin = instantiate(&runtime, limits());
    assert_eq!(
        plugin.call("grow", &[1]),
        Ok(vec![1]),
        "the second page fits under the two-page cap"
    );
    assert_eq!(
        plugin.call("grow", &[1]),
        Ok(vec![u64::from(u32::MAX)]),
        "`memory.grow` returns -1 past the cap, and the call goes on"
    );
}

#[test]
fn growing_a_table_past_its_cap_fails_inside_the_plugin() {
    let runtime = WasmtimeRuntime::new().unwrap();
    // `table.grow` costs fuel for each element it adds.
    let mut plugin = instantiate(
        &runtime,
        Limits {
            fuel: u64::MAX,
            ..limits()
        },
    );
    assert_eq!(
        plugin.call("grow_table", &[1]),
        Ok(vec![0]),
        "a table may grow under the cap"
    );
    let cap = u64::try_from(TABLE_ELEMENTS).unwrap();
    assert_eq!(
        plugin.call("grow_table", &[cap]),
        Ok(vec![u64::from(u32::MAX)]),
        "`table.grow` returns -1 past the cap"
    );
}

#[test]
fn calls_are_checked_against_the_export() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let mut plugin = instantiate(&runtime, limits());
    let no_such_export = |name: &str| Err(PluginError::NoSuchExport(name.into()));
    assert_eq!(
        plugin.call("missing", &[]),
        no_such_export("missing"),
        "unknown name"
    );
    assert_eq!(
        plugin.call("alloc", &[]),
        no_such_export("alloc"),
        "too few arguments"
    );
    assert_eq!(
        plugin.call("alloc", &[u64::MAX]),
        no_such_export("alloc"),
        "an argument too large for i32"
    );
}

#[test]
fn modules_outside_the_abi_are_rejected() {
    let runtime = WasmtimeRuntime::new().unwrap();
    assert!(
        matches!(
            runtime.load(b"not wasm"),
            Err(PluginError::InvalidModule(_))
        ),
        "bytes that aren't a module"
    );
    let host = || Reverse {
        requests: Rc::default(),
    };
    let wasi = runtime
        .load(br#"(module (import "wasi" "fd_write" (func)) (memory (export "memory") 1))"#)
        .unwrap();
    assert!(
        matches!(
            runtime.instantiate(&wasi, limits(), host()),
            Err(PluginError::InvalidModule(_))
        ),
        "an import the host doesn't provide"
    );
    let memoryless = runtime.load(b"(module)").unwrap();
    assert_eq!(
        runtime.instantiate(&memoryless, limits(), host()).err(),
        Some(no_memory()),
        "a module without memory"
    );
    let relaxed_simd = b"(module (func (param v128 v128 v128) (result v128)
        (f32x4.relaxed_madd (local.get 0) (local.get 1) (local.get 2))))";
    assert!(
        matches!(
            runtime.load(relaxed_simd),
            Err(PluginError::InvalidModule(_))
        ),
        "relaxed SIMD, whose results differ between machines"
    );
}

/// Minimal series module whose `call` reads a little-endian `u32` page count from a 4-byte Bind
/// settings payload (`[0x92, 0x06, 0xc4, 0x04, b0, b1, b2, b3]`), attempts `memory.grow(pages)`,
/// and answers with `Response::Error("grew")` or `Response::Error("no")`.
///
/// - `Response::Error("grew")` = `[0x92, 0x02, 0xa4, 'g', 'r', 'e', 'w']` (7 bytes at offset 16).
/// - `Response::Error("no")`   = `[0x92, 0x02, 0xa2, 'n', 'o']`           (5 bytes at offset 32).
const GROW_SERIES: &str = r#"
(module
  (import "achart" "host_call" (func $host_call (param i32 i32) (result i64)))
  (memory (export "memory") 1)
  (data (i32.const 16) "\92\02\a4grew")
  (data (i32.const 32) "\92\02\a2no")
  (global $next (mut i32) (i32.const 64))
  (func (export "alloc") (param $len i32) (result i32)
    (local $ptr i32)
    (local.set $ptr (global.get $next))
    (global.set $next (i32.add (global.get $next) (local.get $len)))
    (local.get $ptr))
  (func (export "free") (param i32 i32))
  (func (export "call") (param $ptr i32) (param $len i32) (result i64)
    (local $pages i32)
    (local.set $pages (i32.load (i32.add (local.get $ptr) (i32.const 4))))
    (if (result i64) (i32.eq (memory.grow (local.get $pages)) (i32.const -1))
      (then (i64.or (i64.shl (i64.const 32) (i64.const 32)) (i64.const 5)))
      (else (i64.or (i64.shl (i64.const 16) (i64.const 32)) (i64.const 7))))))
"#;

#[test]
fn series_default_memory_limit_is_256_mib() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let module = runtime.load(GROW_SERIES.as_bytes()).unwrap();
    let mut series = PluginSeries::start(&runtime, &module, "test.grow", 1_000_000).unwrap();
    assert_eq!(
        series.limits().memory_bytes,
        DEFAULT_SERIES_MEMORY_BYTES,
        "default series memory cap is 256 MiB"
    );
    let grow = |series: &mut PluginSeries<WasmtimePlugin<achart_host::NoHostCalls>>, pages: u32| {
        series.bind(&pages.to_le_bytes(), &[])
    };
    assert_eq!(
        grow(&mut series, 1024),
        Err(SeriesCallError::Plugin("grew".into())),
        "growing by 64 MiB succeeds under the 256 MiB default"
    );
    assert_eq!(
        grow(&mut series, 3072),
        Err(SeriesCallError::Plugin("no".into())),
        "growing past 256 MiB (to 4097 pages) is refused"
    );
    assert_eq!(
        grow(&mut series, 3071),
        Err(SeriesCallError::Plugin("grew".into())),
        "growing to exactly 256 MiB (4096 pages) succeeds"
    );
    assert_eq!(
        grow(&mut series, 1),
        Err(SeriesCallError::Plugin("no".into())),
        "one page past 256 MiB is refused"
    );
}

#[test]
fn series_custom_memory_limit_is_enforced() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let module = runtime.load(GROW_SERIES.as_bytes()).unwrap();
    let custom = Limits {
        memory_bytes: 2 * PAGE,
        ..Limits::for_series(1_000_000)
    };
    let mut tight =
        PluginSeries::start_with_limits(&runtime, &module, custom, "test.grow", 1_000_000).unwrap();
    assert_eq!(tight.limits().memory_bytes, 2 * PAGE);
    assert_eq!(
        tight.bind(&1_u32.to_le_bytes(), &[]),
        Err(SeriesCallError::Plugin("grew".into())),
        "second page fits under custom 2-page cap"
    );
    assert_eq!(
        tight.bind(&1_u32.to_le_bytes(), &[]),
        Err(SeriesCallError::Plugin("no".into())),
        "third page is refused under custom 2-page cap"
    );
}

#[test]
fn debug_output_hides_wasmtime_internals() {
    let runtime = WasmtimeRuntime::new().unwrap();
    assert_eq!(format!("{runtime:?}"), "WasmtimeRuntime { .. }", "runtime");
    assert_eq!(format!("{:?}", runtime.ticker()), "Ticker { .. }", "ticker");
    assert_eq!(
        format!("{:?}", instantiate(&runtime, limits())),
        "WasmtimePlugin { deadline_ticks: None, .. }",
        "plugin"
    );
}

/// Exports that are refused memory and trap in one way or another. It starts with one page, and
/// [`limits`] allows a second.
const REFUSED: &str = r#"
(module
  (import "achart" "host_call" (func $host_call (param i32 i32) (result i64)))
  (memory (export "memory") 1)
  (func (export "alloc") (param $len i32) (result i32)
    (if (i32.gt_u (local.get $len) (i32.const 8)) (then (call $refused)))
    (i32.const 0))
  (func (export "free") (param i32 i32))
  (func $refused (drop (memory.grow (i32.const 2))))
  (func (export "refused") (call $refused))
  (func (export "trap") unreachable)
  (func (export "abort") (call $refused) unreachable)
  (func $alloc_error (export "alloc_error") (call $refused) (call $panicking))
  (func $panicking unreachable)
  (func (export "panic") (call $refused) (call $panicking))
  (func (export "divide") (param i32) (result i32)
    (call $refused)
    (i32.div_u (i32.const 1) (local.get 0)))
  (func (export "grow_again") (call $refused) (drop (memory.grow (i32.const 1))) unreachable)
  (func (export "ask_host") (call $refused)
    (drop (call $host_call (i32.const 0) (i32.const 0)))
    unreachable))
"#;

/// Answers every host call with nothing.
struct Silent;

impl HostCall for Silent {
    fn host_call(&mut self, _: &mut dyn Plugin, _: u32, _: u32) -> Result<u64, PluginError> {
        Ok(0)
    }
}

/// Tries to answer each host call with a few bytes, then with many, and notes what came of it.
struct Answers(Rc<RefCell<Vec<PluginError>>>);

impl HostCall for Answers {
    fn host_call(&mut self, plugin: &mut dyn Plugin, _: u32, _: u32) -> Result<u64, PluginError> {
        for answer in [&b"abc"[..], b"more than 8 bytes"] {
            let refused = copy_in(plugin, answer).unwrap_err();
            self.0.borrow_mut().push(refused);
        }
        Ok(0)
    }
}

#[test]
fn a_host_call_learns_whether_the_plugin_was_refused_memory_for_the_answer() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let module = runtime.load(REFUSED.as_bytes()).unwrap();
    let noted = Rc::new(RefCell::new(Vec::new()));
    let host = Answers(Rc::clone(&noted));
    let mut plugin = runtime.instantiate(&module, limits(), host).unwrap();
    plugin.call("ask_host", &[]).unwrap_err();
    let noted = noted.take();
    assert!(
        matches!(noted[..], [PluginError::Abi(_), PluginError::OutOfMemory]),
        "{noted:?}"
    );
}

#[test]
fn a_trap_is_out_of_memory_only_if_a_refusal_caused_it() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let module = runtime.load(REFUSED.as_bytes()).unwrap();
    let mut plugin = runtime.instantiate(&module, limits(), Silent).unwrap();
    for (export, out_of_memory, why) in [
        ("abort", true, "nothing shows that it went on"),
        ("alloc_error", true, "Rust's handler, which may panic"),
        ("panic", false, "it handled the refusal and panicked later"),
        ("grow_again", false, "it got memory after the refusal"),
        ("ask_host", false, "it called the host after the refusal"),
        ("trap", false, "it wasn't refused anything"),
    ] {
        let error = plugin.call(export, &[]).unwrap_err();
        assert_eq!(
            error == PluginError::OutOfMemory,
            out_of_memory,
            "{export}: {why}: {error}"
        );
    }
    let divided = plugin.call("divide", &[0]).unwrap_err();
    assert!(matches!(divided, PluginError::Trap(_)), "{divided}");
    assert_eq!(plugin.call("refused", &[]), Ok(vec![]));
    let later = plugin.call("trap", &[]).unwrap_err();
    assert!(
        matches!(later, PluginError::Trap(_)),
        "the refusal was in an earlier call: {later}"
    );
    assert_eq!(
        copy_in(&mut plugin, b"more than 8 bytes"),
        Err(PluginError::OutOfMemory),
        "`alloc` was refused memory"
    );
    let unasked = copy_in(&mut plugin, b"abc").unwrap_err();
    assert!(
        matches!(unasked, PluginError::Abi(_)),
        "a plugin can't choose the reason by returning 0: {unasked}"
    );
}

/// Ways a Rust plugin meets a refusal of 1 GiB.
const RUST_REFUSED: &str = r#"
use std::hint::black_box;
const GIB: usize = 1 << 30;
#[unsafe(no_mangle)] pub extern "C" fn collection() {
    drop(black_box(vec![1u8; black_box(GIB)]));
}
#[unsafe(no_mangle)] pub extern "C" fn handled_then_panic() {
    assert!(Vec::<u8>::new().try_reserve_exact(black_box(GIB)).is_err());
    let list = black_box([1, 2]);
    black_box(list[black_box(9)]);
}
#[unsafe(no_mangle)] pub extern "C" fn unwrapped() {
    Vec::<u8>::new().try_reserve_exact(black_box(GIB)).unwrap();
}
"#;

/// [`RUST_REFUSED`] as `rustc` builds it with `strip`.
fn rust_refused(strip: &str) -> Vec<u8> {
    let folder =
        std::env::temp_dir().join(format!("achart-refused-{strip}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let source = folder.join("refused.rs");
    std::fs::write(&source, RUST_REFUSED).unwrap();
    let rustc = std::path::Path::new(env!("CARGO"))
        .with_file_name(format!("rustc{}", std::env::consts::EXE_SUFFIX));
    let built = std::process::Command::new(rustc)
        .args(["--edition=2024", "--crate-type=cdylib", "-Copt-level=1"])
        .args([
            "--target=wasm32-unknown-unknown",
            &format!("-Cstrip={strip}"),
        ])
        .arg("--out-dir")
        .arg(&folder)
        .arg(&source)
        .status()
        .unwrap();
    assert!(built.success());
    let wasm = std::fs::read(folder.join("refused.wasm")).unwrap();
    std::fs::remove_dir_all(folder).unwrap();
    wasm
}

#[test]
fn rusts_own_functions_tell_a_refusal_from_a_later_panic_unless_stripped() {
    let runtime = WasmtimeRuntime::new().unwrap();
    // ADR 0014 lists the guesses that are wrong: a stripped plugin that handled the refusal, and
    // a refusal that the plugin turned into a panic itself.
    for (strip, handled_then_panic, unwrapped) in [("none", false, false), ("symbols", true, true)]
    {
        let module = runtime.load(&rust_refused(strip)).unwrap();
        let limits = Limits {
            fuel: u64::MAX,
            memory_bytes: 256 * PAGE,
            deadline_ticks: None,
        };
        let mut plugin = runtime.instantiate(&module, limits, Silent).unwrap();
        for (export, out_of_memory) in [
            ("collection", true),
            ("handled_then_panic", handled_then_panic),
            ("unwrapped", unwrapped),
        ] {
            let error = plugin.call(export, &[]).unwrap_err();
            assert_eq!(
                error == PluginError::OutOfMemory,
                out_of_memory,
                "{export}, strip = {strip}: {error}"
            );
        }
    }
}

#[test]
fn a_start_function_can_run_out_of_memory() {
    let runtime = WasmtimeRuntime::new().unwrap();
    let start = |body: &str| {
        let wat = format!(
            "(module (memory (export \"memory\") 1) (func $start {body} unreachable) (start $start))"
        );
        let module = runtime.load(wat.as_bytes()).unwrap();
        runtime
            .instantiate(&module, limits(), Silent)
            .err()
            .unwrap()
    };
    assert_eq!(
        start("(drop (memory.grow (i32.const 2)))"),
        PluginError::OutOfMemory
    );
    assert!(matches!(start(""), PluginError::Trap(_)));
}

#[test]
fn watching_the_limits_changes_none() {
    let mut watched = WatchedLimits {
        limits: StoreLimitsBuilder::new()
            .memory_size(PAGE)
            .table_elements(2)
            .instances(3)
            .tables(4)
            .memories(5)
            .trap_on_grow_failure(true)
            .build(),
        memory_refused: false,
    };
    assert_eq!(watched.instances(), 3);
    assert_eq!(watched.tables(), 4);
    assert_eq!(watched.memories(), 5);
    assert!(watched.table_growing(0, 2, None).unwrap());
    assert!(watched.table_growing(0, 3, None).is_err());
    assert!(watched.memory_growing(0, PAGE, None).unwrap());
    let failed = || wasmtime::Error::msg("the computer has none left");
    assert!(watched.table_grow_failed(failed()).is_err());
    assert!(!watched.memory_refused, "a table isn't memory");
    assert!(watched.memory_grow_failed(failed()).is_err());
    assert!(watched.memory_refused);
}
