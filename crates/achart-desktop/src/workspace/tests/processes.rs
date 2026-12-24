//! The locks on stores in real processes (ADR 0021, #1118). Each test starts this test program again
//! for one of the tests below, which does its part only then.

use std::env;
use std::fs;
use std::io::{BufRead as _, BufReader, stdin};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use achart_host::MAX_CLAIMS;

use super::{PLUGINS_FOLDER, empty_folder, host};
use crate::locks::NoLock;
use crate::storage::FileStorage;
use crate::storage::tests::{lock_claim, lock_store, value};

/// The variable that gives a test in another process the workspace's folder.
const FOLDER: &str = "ACHART_TEST_WORKSPACE";
/// What the other process prints once its part is done.
const DONE: &str = "the other process is done";

/// This program, to run only `test` of this module on `folder`.
fn other_process(program: &str, before: &[&str], test: &str, folder: &Path) -> Command {
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut command = Command::new(program);
    command
        .args(before)
        .args([&format!("{module}::{test}"), "--exact", "--nocapture"])
        .env(FOLDER, folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    command
}

/// The workspace's folder if this is the other process.
fn folder() -> Option<PathBuf> {
    env::var_os(FOLDER).map(PathBuf::from)
}

/// Waits until `process` prints [`DONE`].
fn wait_until_done(process: &mut Child) {
    let lines = BufReader::new(process.stdout.take().unwrap()).lines();
    let mut lines = lines.map(Result::unwrap);
    assert!(lines.any(|line| line.contains(DONE)), "it ended early");
}

#[test]
fn a_process_that_is_killed_frees_its_names_and_stores() {
    let folder = empty_folder("process-killed");
    let stores = folder.join(PLUGINS_FOLDER);
    let mut ours = FileStorage::new(&stores, 100);
    ours.start_step();
    let program = env::current_exe().unwrap();
    let program = program.to_str().unwrap();
    let mut other = other_process(program, &[], "holds_a_name_and_a_store", &folder)
        .spawn()
        .unwrap();
    wait_until_done(&mut other);
    assert!(lock_claim(&mut ours, "test.a", "main").is_none());
    assert!(matches!(lock_store(&stores, "test.a"), Err(NoLock::Taken)));
    other.kill().unwrap();
    let ended = other.wait().unwrap();
    assert!(!ended.success(), "it didn't end by itself");
    assert!(lock_claim(&mut ours, "test.a", "main").is_some());
    assert!(lock_store(&stores, "test.a").is_ok());
    let kept = value(&mut ours, "test.a", "main").unwrap();
    assert_eq!(kept, Some(vec![7]), "what it wrote before");
    drop(ours);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn holds_a_name_and_a_store() {
    let Some(folder) = folder() else { return };
    let stores = folder.join(PLUGINS_FOLDER);
    let mut storage = FileStorage::new(&stores, 100);
    let name = lock_claim(&mut storage, "test.a", "main").unwrap();
    crate::storage::tests::set(&mut storage, "test.a", "main", &[7]);
    let store = lock_store(&stores, "test.a").unwrap();
    println!("{DONE}");
    // Until it is killed, or the process that started it ends.
    let _ended = stdin().read_line(&mut String::new());
    drop((name, store));
}

/// macOS lets an app that was started from the Finder open 256 files. A save-as holds each name in
/// the old folder and in the new one for a moment.
#[cfg(unix)]
#[test]
fn a_save_works_with_every_name_held_twice_and_256_open_files() {
    let folder = empty_folder("process-files");
    let program = env::current_exe().unwrap();
    let before = [
        "-c",
        "ulimit -n 256 && exec \"$0\" \"$@\"",
        program.to_str().unwrap(),
    ];
    let ended = other_process("/bin/sh", &before, "saves_with_every_name_held", &folder)
        .output()
        .unwrap();
    let printed = String::from_utf8(ended.stdout).unwrap();
    assert!(ended.status.success(), "{printed}");
    assert!(printed.contains(DONE), "{printed}");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn saves_with_every_name_held() {
    let Some(folder) = folder() else { return };
    let mut host = host(&folder.join("stores"));
    let mut names = Vec::new();
    for name in 0..2 * MAX_CLAIMS {
        let mut storage = host.storage.borrow_mut();
        let plugin = format!("test.own{}", name % 4);
        crate::storage::tests::set(&mut storage, &plugin, "k", &[7]);
        names.push(lock_claim(&mut storage, &plugin, &name.to_string()).unwrap());
    }
    let workspace = folder.join("workspace");
    host.save_workspace(&workspace, &[]).unwrap();
    host.save_workspace(&workspace, &[]).unwrap();
    println!("{DONE}");
}
