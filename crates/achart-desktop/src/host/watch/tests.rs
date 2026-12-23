use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use achart_core::{NodeId, Timestamp};
use achart_host::manifest::Permission;

use super::{Poll, WATCH_INTERVAL};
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

/// A host as [`watching`] gives, with a watch that has no thread: the test calls
/// [`Poll::check`] where the thread would, so nothing depends on when threads run.
fn watching_by_hand(folder: &Path) -> (Host, NodeId, PathBuf, Receiver<()>, Poll) {
    let (mut host, node, path, rings) = watching(folder);
    let wake = host.loads.wake().clone();
    // Registering it stops the watch that has a thread.
    let poll = host
        .loads
        .watches
        .register(COUNTER.into(), path.clone(), storage(), wake);
    (host, node, path, rings, poll)
}

/// Puts `wasm` at `path` by renaming a finished file into place, so a watch's thread can't find
/// it half written.
fn replace_file(path: &Path, wasm: &[u8]) {
    let written = path.with_extension("new");
    fs::write(&written, wasm).unwrap();
    fs::rename(&written, path).unwrap();
}

/// Appends `part` to the file at `path`, as a build that writes in parts does.
fn append(path: &Path, part: &[u8]) {
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(part).unwrap();
}

#[test]
fn a_written_build_reloads_the_plugin() {
    let folder = empty_folder("watch-whole");
    let (mut host, node, path, rings) = watching(&folder);

    replace_file(&path, &wasm("achart-test-plugin-counter-next"));
    let finished = finish_after_wakes(&mut host, &rings, 1);

    assert!(matches!(&finished[0].result, Ok(Some(_))), "{finished:?}");
    wake_and_step(&mut host, node, 2);
    assert_eq!(i64s(&host, node, "count"), [10], "the new build runs");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_build_written_in_parts_reloads_the_plugin_once() {
    let folder = empty_folder("watch-parts");
    let (mut host, node, path, rings, mut poll) = watching_by_hand(&folder);
    let next = wasm("achart-test-plugin-counter-next");
    let (first, rest) = next.split_at(next.len() / 3);
    let (second, third) = rest.split_at(rest.len() / 2);

    fs::write(&path, first).unwrap();
    poll.check();
    for part in [second, third] {
        append(&path, part);
        poll.check();
    }
    assert!(rings.try_recv().is_err(), "the file changed at every check");
    poll.check();
    let finished = finish_after_wakes(&mut host, &rings, 1);

    assert_eq!(finished.len(), 1, "{finished:?}");
    assert!(matches!(&finished[0].result, Ok(Some(_))), "{finished:?}");
    wake_and_step(&mut host, node, 2);
    assert_eq!(i64s(&host, node, "count"), [10], "the new build runs");
    poll.check();
    assert!(host.finish_loads().is_empty(), "nothing more to report");
    assert!(!host.is_compiling(COUNTER), "no second reload");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_build_that_stalls_halfway_reloads_the_plugin_once_it_ends() {
    let folder = empty_folder("watch-stalled");
    let (mut host, node, path, rings, mut poll) = watching_by_hand(&folder);
    let next = wasm("achart-test-plugin-counter-next");
    let (first, rest) = next.split_at(next.len() / 2);

    // The half holds for an interval, so the watch takes it for a finished build.
    fs::write(&path, first).unwrap();
    poll.check();
    poll.check();
    let finished = finish_after_wakes(&mut host, &rings, 1);
    assert!(finished[0].result.is_err(), "{finished:?}");
    wake_and_step(&mut host, node, 2);
    assert_eq!(i64s(&host, node, "count"), [2], "the old module runs on");

    append(&path, rest);
    poll.check();
    poll.check();
    let finished = finish_after_wakes(&mut host, &rings, 1);
    assert!(matches!(&finished[0].result, Ok(Some(_))), "{finished:?}");
    wake_and_step(&mut host, node, 3);
    assert_eq!(i64s(&host, node, "count"), [10], "the new build runs");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_build_that_arrives_while_the_previous_one_compiles_takes_its_place() {
    let folder = empty_folder("watch-newer");
    let (mut host, node, path, rings, mut poll) = watching_by_hand(&folder);

    // The counter again with an empty custom section named `x`, so the file's length changes.
    let mut previous = wasm("achart-test-plugin-counter");
    previous.extend([0, 2, 1, b'x']);
    replace_file(&path, &previous);
    poll.check();
    poll.check();
    assert!(host.finish_loads().is_empty(), "the reload only began");
    assert!(host.is_compiling(COUNTER));
    replace_file(&path, &wasm("achart-test-plugin-counter-next"));
    poll.check();
    poll.check();
    let finished = finish_after_wakes(&mut host, &rings, 1);

    assert_eq!(finished.len(), 1, "{finished:?}");
    assert!(matches!(&finished[0].result, Ok(Some(_))), "{finished:?}");
    wake_and_step(&mut host, node, 2);
    assert_eq!(i64s(&host, node, "count"), [10], "the newer build runs");
    let _cleanup = fs::remove_dir_all(&folder);
}

#[test]
fn a_build_that_cannot_replace_the_plugin_reaches_the_app() {
    let folder = empty_folder("watch-refused");
    let (mut host, node, path, rings) = watching(&folder);

    replace_file(&path, &wasm("achart-test-plugin-logger"));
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
