use std::fs;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use achart_host::read_manifest;

use crate::host::tests::{host, no_settings, wasm};
use crate::host::{Host, PluginLoaded};
use crate::tests::empty_folder;
use crate::{DesktopError, YourDefaults};

/// How long a test waits for a worker. The test plugins compile in under a second, or come from
/// the shared test cache, so 10 s is far above it. It stays below CI's 20 s mutant timeout, so a
/// mutant that loses a wake fails a test instead of timing out.
pub(crate) const COMPILE_WAIT: Duration = Duration::from_secs(10);

/// A channel that gets a message each time a worker wakes `host`'s event loop.
pub(crate) fn rings(host: &Host) -> Receiver<()> {
    let (rang, rings) = mpsc::channel();
    host.loads.wake().set(move || {
        let _test_over = rang.send(());
    });
    rings
}

/// Waits until a worker wakes the loop, as the event loop does.
pub(crate) fn wait_for_wake(rings: &Receiver<()>) {
    rings
        .recv_timeout(COMPILE_WAIT)
        .expect("the worker woke the loop");
}

/// Finishes loads each time a worker wakes the loop, as the event loop does, until `loads`
/// have finished. A worker rings after it sends its module, so a ring can arrive after the
/// test already took that module, and a wake may bring nothing new.
pub(crate) fn finish_after_wakes(
    host: &mut Host,
    rings: &Receiver<()>,
    loads: usize,
) -> Vec<PluginLoaded> {
    let mut finished = Vec::new();
    while finished.len() < loads {
        wait_for_wake(rings);
        finished.extend(host.finish_loads());
    }
    finished
}

/// Waits until the module of every load begun so far has arrived. A cancelled load's worker
/// still sends its module, so this waits for it too.
pub(crate) fn wait_for_modules(host: &Host, loads: usize) {
    let mut arrived = Vec::new();
    for _ in 0..loads {
        arrived.push(
            host.loads
                .modules
                .recv_timeout(COMPILE_WAIT)
                .expect("the module arrived"),
        );
    }
    for compiled in arrived {
        host.loads.sender.send(compiled).unwrap();
    }
}

#[test]
fn a_load_compiles_on_a_worker_and_finishes_on_the_loop() {
    let folder = empty_folder("load-on-loop");
    let mut host = host(&folder);
    let rings = rings(&host);
    let wasm = wasm("achart-test-plugin-counter");
    let manifest = read_manifest(&wasm).unwrap();

    let id = host.begin_load(wasm, manifest.permissions.clone()).unwrap();

    assert_eq!(id, manifest.id);
    assert!(
        host.is_compiling(&id),
        "it compiles until the loop finishes it"
    );
    assert!(
        host.manifest(&id).is_none(),
        "it isn't loaded while it compiles"
    );
    assert!(
        matches!(
            host.add_node(&id, no_settings(), YourDefaults::none()),
            Err(DesktopError::UnknownPlugin(_))
        ),
        "a node of it can't start yet"
    );
    wait_for_wake(&rings);
    let finished = host.finish_loads();
    assert_eq!(finished.len(), 1, "{finished:?}");
    let loaded = finished.into_iter().next().unwrap();
    assert_eq!(loaded.plugin, id);
    assert!(loaded.result.is_ok(), "{:?}", loaded.result);
    assert!(!host.is_compiling(&id));
    assert_eq!(host.manifest(&id), Some(&manifest));
    assert_eq!(
        host.grants(&id).unwrap().permissions(),
        manifest.permissions
    );
    host.add_node(&id, no_settings(), YourDefaults::none())
        .unwrap();
    assert!(host.finish_loads().is_empty(), "each load finishes once");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_second_load_of_a_compiling_plugin_is_busy() {
    let folder = empty_folder("load-busy");
    let mut host = host(&folder);
    let wasm = wasm("achart-test-plugin-counter");
    let id = host.begin_load(wasm.clone(), Vec::new()).unwrap();

    let again = host.begin_load(wasm.clone(), Vec::new());
    assert!(
        matches!(&again, Err(DesktopError::Compiling(busy)) if *busy == id),
        "{again:?}"
    );
    let now = host.load_plugin(&wasm, &[]);
    assert!(
        matches!(&now, Err(DesktopError::Compiling(busy)) if *busy == id),
        "{now:?}"
    );

    wait_for_modules(&host, 1);
    let finished = host.finish_loads();
    assert_eq!(finished.len(), 1, "only the first load ran: {finished:?}");
    let refused = host.begin_load(wasm, Vec::new());
    assert!(
        matches!(&refused, Err(DesktopError::AlreadyLoaded(loaded)) if *loaded == id),
        "{refused:?}"
    );
    assert!(
        !host.is_compiling(&id),
        "a refused load leaves nothing compiling"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn unloading_a_compiling_plugin_drops_its_module() {
    let folder = empty_folder("load-unload");
    let mut host = host(&folder);
    let id = host
        .begin_load(wasm("achart-test-plugin-counter"), Vec::new())
        .unwrap();

    let unloaded = host.unload_plugin(&id).unwrap();

    assert_eq!(unloaded, crate::Unloaded::default());
    assert!(!host.is_compiling(&id));
    wait_for_modules(&host, 1);
    assert!(host.finish_loads().is_empty(), "the module was dropped");
    assert!(host.manifest(&id).is_none(), "the plugin isn't loaded");
    assert!(
        host.unload_plugin(&id).is_err(),
        "a second unload finds nothing"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_cancelled_loads_module_does_not_finish_a_later_load() {
    let folder = empty_folder("load-cancel-again");
    let mut host = host(&folder);
    let good = wasm("achart-test-plugin-counter");
    // The cancelled load's module doesn't compile, so if it finished the later load, the
    // result would be an error.
    let id = host.begin_load(broken_code(&good), Vec::new()).unwrap();
    assert!(host.cancel_load(&id));
    assert!(!host.cancel_load(&id), "nothing is left to cancel");
    // Its module arrives first, while the later load compiles.
    wait_for_modules(&host, 1);
    let manifest = read_manifest(&good).unwrap();

    host.begin_load(good, manifest.permissions.clone()).unwrap();
    wait_for_modules(&host, 2);
    let finished = host.finish_loads();

    assert_eq!(
        finished.len(),
        1,
        "only the later load finished: {finished:?}"
    );
    assert!(
        finished.iter().all(|loaded| loaded.result.is_ok()),
        "{finished:?}"
    );
    assert_eq!(
        host.grants(&id).unwrap().permissions(),
        manifest.permissions
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_module_that_arrived_before_the_loop_set_its_wake_doesnt_stop_later_wakes() {
    let folder = empty_folder("load-early");
    let mut host = host(&folder);
    let wasm = wasm("achart-test-plugin-counter");
    // No wake is set yet, as before the event loop starts: the ring is left pending.
    let id = host.begin_load(wasm.clone(), Vec::new()).unwrap();
    wait_for_modules(&host, 1);
    let rings = rings(&host);

    assert_eq!(
        host.finish_loads().len(),
        1,
        "the loop finishes it when it starts"
    );
    host.unload_plugin(&id).unwrap();
    host.begin_load(wasm, Vec::new()).unwrap();

    // The first worker's ring may still arrive after the wake was set. If the finish above
    // left the wake pending, the second worker's ring would wake nothing and this would time
    // out.
    assert_eq!(finish_after_wakes(&mut host, &rings, 1).len(), 1);
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_module_that_does_not_compile_is_reported_and_leaves_nothing_loaded() {
    let folder = empty_folder("load-invalid");
    let mut host = host(&folder);
    let rings = rings(&host);
    let good = wasm("achart-test-plugin-counter");
    // Keep the counter's custom sections, which the loop reads, and break what only the
    // worker's compile checks.
    let manifest = read_manifest(&good).unwrap();
    let broken = broken_code(&good);
    assert!(read_manifest(&broken).is_ok(), "the sections still read");

    let id = host.begin_load(broken, Vec::new()).unwrap();
    wait_for_wake(&rings);
    let finished = host.finish_loads();

    assert_eq!(finished.len(), 1);
    let loaded = finished.into_iter().next().unwrap();
    assert_eq!(loaded.plugin, manifest.id);
    assert!(
        matches!(loaded.result, Err(DesktopError::Plugin(_))),
        "{:?}",
        loaded.result
    );
    assert!(host.manifest(&id).is_none());
    assert!(!host.is_compiling(&id));
    assert!(
        host.bus()
            .commands()
            .iter()
            .all(|command| command.plugin != id),
        "its commands aren't on the bus"
    );
    // The plugin can be loaded once it is fixed.
    host.load_plugin(&good, &[]).unwrap();
    let _cleanup = fs::remove_dir_all(&folder);
}

/// `wasm` with an empty type section after its other sections. The host's section reader
/// skips it, but the type section must come first, so the module doesn't validate.
pub(crate) fn broken_code(wasm: &[u8]) -> Vec<u8> {
    let mut broken = wasm.to_vec();
    // Section 1 (types), 1 byte long, holding 0 types.
    broken.extend_from_slice(&[1, 1, 0]);
    broken
}

#[test]
fn a_compile_is_known_as_a_load_or_a_reload() {
    use crate::Approval;
    use crate::host::loading::LoadKind::{New, Reload};
    let folder = empty_folder("load-kind");
    let mut host = host(&folder);
    let counter = wasm("achart-test-plugin-counter");
    let id = read_manifest(&counter).unwrap().id;
    assert!(!host.loads.is_compiling_as(&id, New), "nothing compiles");
    assert!(!host.loads.is_compiling_as(&id, Reload), "nothing compiles");

    host.begin_load(counter.clone(), Vec::new()).unwrap();
    assert!(host.loads.is_compiling_as(&id, New), "a load");
    assert!(!host.loads.is_compiling_as(&id, Reload), "not a reload");
    wait_for_modules(&host, 1);
    assert_eq!(host.finish_loads().len(), 1);

    let asked = Approval {
        asked: vec![achart_host::manifest::Permission::Storage],
        approved: Vec::new(),
    };
    host.begin_reload(&id, counter, &asked).unwrap();
    assert!(host.loads.is_compiling_as(&id, Reload), "a reload");
    assert!(!host.loads.is_compiling_as(&id, New), "not a load");
    let _cleanup = fs::remove_dir_all(&folder);
}
