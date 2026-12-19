use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use achart_core::{NodeId, Timestamp};
use achart_host::manifest::Permission;

use super::WATCH_INTERVAL;
use crate::host::loading::tests::{finish_after_wakes, rings};
use crate::host::tests::{add, host, i64s, wake_and_step, wasm};
use crate::tests::empty_folder;
use crate::{Approval, DesktopError, Host, ReloadRefused};

const COUNTER: &str = "test.counter";

fn storage() -> Approval {
    Approval {
        asked: vec![Permission::Storage],
        approved: vec![Permission::Storage],
    }
}

/// A host running a counter node whose module is watched at `plugin.wasm` in `folder`, and the
/// channel the loop's wakes ring.
fn watching(folder: &Path) -> (Host, NodeId, PathBuf, Receiver<()>) {
    let mut host = host(folder);
    let node = add(&mut host, "achart-test-plugin-counter");
    host.step(Timestamp(1)).unwrap();
    let path = folder.join("plugin.wasm");
    fs::create_dir_all(folder).unwrap();
    fs::write(&path, wasm("achart-test-plugin-counter")).unwrap();
    let rings = rings(&host);
    host.watch_plugin_file(COUNTER, path.clone(), storage())
        .unwrap();
    assert!(host.is_watched(COUNTER));
    (host, node, path, rings)
}

/// Waits up to four intervals, long enough for a watch to see a change, wait for it to hold
/// and send it, and returns how many loads finished. The first wait ends early on a wake, from
/// a reload that shouldn't happen or a compile ringing late, so a second wait covers the rest.
fn finish_loads_after_quiet_wait(host: &mut Host, rings: &Receiver<()>) -> usize {
    let _woken = rings.recv_timeout(3 * WATCH_INTERVAL);
    let _woken_again = rings.recv_timeout(WATCH_INTERVAL);
    host.finish_loads().len()
}

/// Waits for `wait` without sleeping the thread on the wall clock, which clippy forbids; no
/// worker rings `rings` meanwhile.
fn pause(rings: &Receiver<()>, wait: Duration) {
    let _woken = rings.recv_timeout(wait);
}

#[test]
fn a_build_written_in_parts_reloads_the_plugin_once() {
    let folder = empty_folder("watch-parts");
    let (mut host, node, path, rings) = watching(&folder);
    let next = wasm("achart-test-plugin-counter-next");
    let third = next.len() / 3;

    // The writes are half an interval apart, so the build takes a whole interval and a check
    // lands while the file is unfinished.
    fs::write(&path, next.get(..third).unwrap()).unwrap();
    for part in [next.get(third..2 * third), next.get(2 * third..)] {
        pause(&rings, WATCH_INTERVAL / 2);
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(part.unwrap()).unwrap();
    }
    let finished = finish_after_wakes(&mut host, &rings, 1);

    assert_eq!(finished.len(), 1, "{finished:?}");
    assert!(
        matches!(&finished[0].result, Ok(Some(_))),
        "{:?}",
        finished[0].result
    );
    wake_and_step(&mut host, node, 2);
    assert_eq!(i64s(&host, node, "count"), [10], "the new build runs");
    assert_eq!(
        finish_loads_after_quiet_wait(&mut host, &rings),
        0,
        "no second reload"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_build_that_cannot_replace_the_plugin_reaches_the_app() {
    let folder = empty_folder("watch-refused");
    let (mut host, node, path, rings) = watching(&folder);

    fs::write(&path, wasm("achart-test-plugin-logger")).unwrap();
    let finished = finish_after_wakes(&mut host, &rings, 1);

    assert_eq!(finished[0].plugin, COUNTER);
    assert!(
        matches!(
            &finished[0].result,
            Err(DesktopError::Reload(ReloadRefused::OtherPlugin(id))) if id == "test.logger"
        ),
        "{:?}",
        finished[0].result
    );
    wake_and_step(&mut host, node, 2);
    assert_eq!(i64s(&host, node, "count"), [2], "the old module runs on");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_stopped_watch_reloads_nothing() {
    let folder = empty_folder("watch-stop");
    let (mut host, _node, path, rings) = watching(&folder);

    assert!(host.unwatch_plugin_file(COUNTER));
    assert!(!host.unwatch_plugin_file(COUNTER), "it was stopped");
    assert!(!host.is_watched(COUNTER));
    fs::write(&path, wasm("achart-test-plugin-counter-next")).unwrap();

    assert_eq!(finish_loads_after_quiet_wait(&mut host, &rings), 0);
    assert!(!host.is_compiling(COUNTER));
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn unloading_the_plugin_stops_its_watch() {
    let folder = empty_folder("watch-unload");
    let (mut host, _node, _path, _rings) = watching(&folder);

    host.unload_plugin(COUNTER).unwrap();

    assert!(!host.is_watched(COUNTER));
    let refused = host.watch_plugin_file(COUNTER, folder.join("plugin.wasm"), storage());
    assert!(
        matches!(&refused, Err(DesktopError::UnknownPlugin(id)) if id == COUNTER),
        "{refused:?}"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_build_is_finished_once_the_file_holds_still_after_a_change() {
    use std::time::{Duration, SystemTime};
    let at = |seconds| Some((100, SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)));
    // (now, previous check, last sent, finished)
    let cases = [
        (at(2), at(2), at(1), true),
        (at(3), at(2), at(1), false),
        (at(2), at(1), at(1), false),
        (at(1), at(1), at(1), false),
        (None, None, at(1), false),
        (at(1), at(1), None, true),
    ];
    for (now, previous, last_sent, finished) in cases {
        assert_eq!(
            super::is_finished_build(now, previous, last_sent),
            finished,
            "now {now:?}, previous {previous:?}, last sent {last_sent:?}"
        );
    }
}

#[test]
fn a_build_that_a_replaced_watch_sent_is_dropped() {
    let folder = empty_folder("watch-replaced");
    let (mut host, _node, path, _rings) = watching(&folder);
    host.watch_plugin_file(COUNTER, path, storage()).unwrap();

    // A build the first watch's thread sent before the second replaced it.
    let stale = super::Built {
        ticket: 0,
        plugin: COUNTER.into(),
        wasm: wasm("achart-test-plugin-counter-next"),
    };
    host.loads.watches.sender.send(stale).unwrap();

    assert!(host.finish_loads().is_empty(), "nothing to report");
    assert!(!host.is_compiling(COUNTER), "no reload began");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_file_past_the_plugin_limit_is_not_read() {
    use crate::MAX_PLUGIN_BYTES;
    let folder = empty_folder("watch-limit");
    fs::create_dir_all(&folder).unwrap();
    let file = |name: &str, length: u64| {
        let path = folder.join(name);
        // Sparse, so the test writes no 64 MiB.
        fs::File::create(&path).unwrap().set_len(length).unwrap();
        path
    };
    let at_limit = file("at-limit.wasm", MAX_PLUGIN_BYTES);
    let past_limit = file("past-limit.wasm", MAX_PLUGIN_BYTES + 1);

    assert_eq!(
        super::stamp(&at_limit).map(|(length, _)| length),
        Some(MAX_PLUGIN_BYTES),
        "a file at the limit is read"
    );
    assert_eq!(super::stamp(&past_limit), None, "one past it isn't");
    assert_eq!(
        super::stamp(&folder.join("missing.wasm")),
        None,
        "nor a missing one"
    );
    let _cleanup = fs::remove_dir_all(&folder);
}
