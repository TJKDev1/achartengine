//! Names that nodes claim in their plugins' stores, in one process and in two that have a
//! workspace open (ADR 0021, #1118). Two hosts in one test lock each other out as two processes
//! do.

use std::fs;
use std::path::{Path, PathBuf};

use achart_abi::{Settings, SettingsCodec as _};
use achart_core::{ColumnValues, NodeDescription, NodeId, Timestamp};

use super::{empty_folder, host, reopening_host};
use crate::Host;
use crate::YourDefaults;
use crate::host::tests::{add, i64s, output, wasm};
use crate::locks::StoresLock;
use crate::storage::tests::{lock_claim, lock_store, value};
use crate::storage::{FileStorage, Stores};

const PACKAGE: &str = "achart-test-plugin-account";
const PLUGIN: &str = "test.account";

/// The settings of a node that keeps the account `name`.
fn account(name: &str) -> Settings {
    Settings::new().with("name", name)
}

fn add_account(host: &mut Host, settings: &Settings) -> NodeId {
    let settings = settings.encode().unwrap();
    host.add_node(PLUGIN, settings, YourDefaults::none())
        .unwrap()
}

/// Whether `node` holds its account's name, and the balance it read or wrote.
fn row(host: &Host, node: NodeId) -> (bool, i64) {
    let ColumnValues::Bool(holds) = &output(host, node).column("holds").unwrap().values else {
        panic!("holds isn't a bool column");
    };
    (holds[0], i64s(host, node, "balance")[0])
}

/// Updates each of `nodes` in `steps` steps from the host's last one on.
fn run(host: &mut Host, nodes: &[NodeId], steps: i64) {
    let from = host.stepped_at().map_or(0, |now| now.0 + 1);
    for now in from..from + steps {
        for &node in nodes {
            assert!(host.graph_mut().wake(node), "{node} is there");
        }
        host.step(Timestamp(now)).unwrap();
    }
}

/// A saved workspace whose one node keeps the account `a`, which holds 3, and a host for each of
/// `sessions` that has it open.
struct Shared {
    folder: PathBuf,
    hosts: Vec<Host>,
    node: NodeId,
}

impl Shared {
    fn new(test: &str, sessions: usize) -> Self {
        let folder = empty_folder(test);
        let mut host = reopening_host(&folder.with_extension("stores"), &[PACKAGE]);
        let node = add_account(&mut host, &account("a"));
        run(&mut host, &[node], 4);
        assert_eq!(row(&host, node), (true, 3));
        host.save_workspace(&folder, &[]).unwrap();
        drop(host);
        let hosts = (0..sessions).map(|_| open(&folder)).collect();
        Self {
            folder,
            hosts,
            node,
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.hosts.clear();
        for folder in [&self.folder, &self.folder.with_extension("stores")] {
            let _ignored = fs::remove_dir_all(folder);
        }
    }
}

/// A host with the workspace in `folder` open.
fn open(folder: &Path) -> Host {
    let mut host = reopening_host(&folder.with_extension("unused"), &[PACKAGE]);
    host.open_workspace(folder).unwrap();
    host
}

#[test]
fn an_account_goes_to_the_next_node_with_all_the_last_one_wrote() {
    let folder = empty_folder("claims-one-host");
    let mut host = host(&folder);
    let first = add(&mut host, PACKAGE);
    let second = add_account(&mut host, &account("main"));
    let other = add_account(&mut host, &account("other"));
    run(&mut host, &[first, second, other], 4);
    assert_eq!(row(&host, first), (true, 3));
    assert_eq!(row(&host, second), (false, 0), "its account is taken");
    assert_eq!(row(&host, other), (true, 3), "its own account");

    assert!(host.graph_mut().remove(first));
    run(&mut host, &[second], 4);
    assert_eq!(row(&host, second), (true, 4), "the 3, and one more");

    let _edits = host.undo().unwrap();
    run(&mut host, &[first, second], 3);
    assert_eq!(row(&host, first), (false, 0), "the undo comes too late");
    assert_eq!(row(&host, second), (true, 7));

    assert!(host.graph_mut().remove(second));
    let _edits = host.undo().unwrap();
    run(&mut host, &[first, second], 3);
    assert_eq!(row(&host, second), (true, 9), "it was built anew");
    assert_eq!(row(&host, first), (false, 0));
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

fn describe(settings: &Settings) -> NodeDescription {
    NodeDescription {
        kind: PLUGIN.into(),
        settings: settings.encode().unwrap(),
        settings_version: 1,
    }
}

/// A host with two nodes that name the account `a`: one that waits for it and one that holds it
/// with a balance of 3. The one that waits comes first in the graph, so it would win a race.
fn one_waits(folder: &Path) -> (Host, NodeId, NodeId) {
    let mut host = host(folder);
    let storage = [achart_host::manifest::Permission::Storage];
    host.load_plugin(&wasm(PACKAGE), &storage).unwrap();
    let waits = add_account(&mut host, &account("b"));
    let holds = add_account(&mut host, &account("a"));
    run(&mut host, &[holds], 4);
    host.replace(waits, describe(&account("a"))).unwrap();
    (host, waits, holds)
}

#[test]
fn an_account_stays_with_a_node_whose_settings_change() {
    let folder = empty_folder("claims-anew");
    let (mut host, waits, holds) = one_waits(&folder);
    let changed = account("a").with("fails_at", 100);
    host.replace(holds, describe(&changed)).unwrap();
    run(&mut host, &[waits, holds], 2);
    assert_eq!(row(&host, waits), (false, 0));
    assert_eq!(row(&host, holds), (true, 4), "a new instance on the 3");

    // Its new settings name another account, which frees this one.
    host.replace(holds, describe(&account("b"))).unwrap();
    run(&mut host, &[waits, holds], 4);
    assert!(row(&host, waits).0);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_account_stays_with_a_node_that_fails() {
    let folder = empty_folder("claims-fails");
    let (mut host, waits, holds) = one_waits(&folder);
    let fails = account("a").with("fails_at", 3);
    host.replace(holds, describe(&fails)).unwrap();
    run(&mut host, &[waits, holds], 2);
    assert!(host.graph_mut().wake(holds));
    assert!(host.step(Timestamp(6)).is_err(), "it fails");
    run(&mut host, &[waits], 3);
    assert_eq!(row(&host, waits), (false, 0), "it still holds the name");
    host.restart(holds).unwrap();
    run(&mut host, &[waits, holds], 2);
    assert_eq!(row(&host, waits), (false, 0));
    assert_eq!(row(&host, holds), (true, 5), "and is back");
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_node_that_failed_once_gets_the_account_later() {
    let folder = empty_folder("claims-failed-once");
    let (mut host, waits, holds) = one_waits(&folder);
    let fails = account("a").with("fails_at", 2);
    host.replace(waits, describe(&fails)).unwrap();
    run(&mut host, &[waits], 1);
    assert!(host.graph_mut().wake(waits));
    let next = host.stepped_at().unwrap().0 + 1;
    assert!(host.step(Timestamp(next)).is_err(), "it fails");
    run(&mut host, &[waits], 2);
    assert_eq!(row(&host, waits), (false, 0), "it updates again");
    let balance = row(&host, holds).1;
    assert!(host.graph_mut().remove(holds));
    run(&mut host, &[waits], 3);
    assert_eq!(row(&host, waits), (true, balance + 1));
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_node_without_the_storage_permission_claims_nothing() {
    let folder = empty_folder("claims-no-grant");
    let mut host = host(&folder);
    host.load_plugin(&wasm(PACKAGE), &[]).unwrap();
    let settings = account("a").encode().unwrap();
    let added = host.add_node(PLUGIN, settings, YourDefaults::none());
    let error = added.unwrap_err().to_string();
    assert!(
        error.contains("wasn't granted the storage permission"),
        "{error}"
    );
    host.step(Timestamp(1)).unwrap();
    assert!(!folder.exists(), "no lock file either");
}

#[test]
fn only_one_process_opens_an_account_of_a_workspace() {
    let mut shared = Shared::new("claims-two-hosts", 2);
    let node = shared.node;
    let [first, second] = &mut shared.hosts[..] else {
        panic!("two hosts")
    };
    run(first, &[node], 3);
    assert_eq!(row(first, node), (true, 5));
    // The second reads the plugin's store and writes another account's balance to it.
    let other = add_account(second, &account("other"));
    run(second, &[node, other], 3);
    assert_eq!(row(second, node), (false, 0));
    assert_eq!(row(second, other), (true, 2));
    run(first, &[node], 2);
    assert_eq!(row(first, node), (true, 7), "its account is its own");
    run(second, &[node, other], 2);
    assert_eq!(row(second, other), (true, 4));

    // Closing the first gives the account to the second, with what the first wrote last.
    drop(shared.hosts.remove(0));
    let second = &mut shared.hosts[0];
    run(second, &[node, other], 3);
    assert_eq!(row(second, node), (true, 8));
    assert_eq!(row(second, other), (true, 7));
}

#[test]
fn a_removed_nodes_account_goes_to_another_process() {
    let mut shared = Shared::new("claims-removed", 2);
    let node = shared.node;
    let [first, second] = &mut shared.hosts[..] else {
        panic!("two hosts")
    };
    run(first, &[node], 3);
    run(second, &[node], 1);
    assert!(first.graph_mut().remove(node));
    // Until the first steps, the name is its.
    run(second, &[node], 2);
    assert_eq!(row(second, node), (false, 0));
    run(first, &[], 1);
    run(second, &[node], 3);
    assert_eq!(row(second, node), (true, 6), "the 5, and one more");
    let _edits = first.undo().unwrap();
    run(first, &[node], 3);
    assert_eq!(row(first, node), (false, 0), "the undo comes too late");
}

#[test]
fn a_copy_of_a_workspace_has_accounts_of_its_own() {
    let mut shared = Shared::new("claims-copy", 1);
    let node = shared.node;
    let copy = empty_folder("claims-copy-to");
    let session = &mut shared.hosts[0];
    run(session, &[node], 3);
    assert_eq!(row(session, node), (true, 5));
    session.save_workspace(&copy, &[]).unwrap();
    // The session went on to the copy and holds the account there, and no longer the old one.
    let mut other = open(&copy);
    run(&mut other, &[node], 3);
    assert_eq!(row(&other, node), (false, 0));
    run(session, &[node], 1);
    assert_eq!(row(session, node), (true, 6), "without a break");
    drop(other);
    shared.hosts.clear();

    let mut original = open(&shared.folder);
    let mut copied = open(&copy);
    run(&mut original, &[node], 3);
    run(&mut copied, &[node], 5);
    assert_eq!(row(&original, node), (true, 7), "from the 5");
    assert_eq!(row(&copied, node), (true, 10), "from the 6");
    let saved = |host: &Host| value(&mut host.storage.borrow_mut(), PLUGIN, "a").unwrap();
    assert_eq!(saved(&original), Some(7_i64.to_le_bytes().to_vec()));
    assert_eq!(saved(&copied), Some(10_i64.to_le_bytes().to_vec()));
    drop((original, copied));
    fs::remove_dir_all(copy).unwrap();
}

#[test]
fn a_save_deletes_the_lock_files_of_stores_nobody_uses() {
    let mut shared = Shared::new("claims-sweep", 1);
    let node = shared.node;
    let session = &mut shared.hosts[0];
    run(session, &[node], 3);
    let old = session.storage.borrow().folder().to_path_buf();
    let locks = |folder: &Path| {
        let names = fs::read_dir(folder).unwrap();
        let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<String> = names.filter(|name| name.contains(' ')).collect();
        names.sort();
        names
    };
    let files = ["claim test.account 61", "in use", "write test.account"];
    assert_eq!(locks(&old), files);
    // The first save from another session makes a folder of its own and sweeps this one, once
    // this session is gone.
    let mut other = reopening_host(&shared.folder.with_extension("stores"), &[PACKAGE]);
    other.save_workspace(&shared.folder, &[]).unwrap();
    assert_eq!(locks(&old), files, "a process uses them");
    shared.hosts.clear();
    other.save_workspace(&shared.folder, &[]).unwrap();
    assert!(!old.exists(), "nothing keeps the folder");
}

#[test]
fn an_account_goes_on_after_a_write_that_failed() {
    let folder = empty_folder("claims-write-fails");
    let mut host = host(&folder);
    let node = add(&mut host, PACKAGE);
    run(&mut host, &[node], 4);
    assert_eq!(row(&host, node), (true, 3));
    let writing = lock_store(&folder, PLUGIN).unwrap();
    run(&mut host, &[node], 3);
    assert_eq!(row(&host, node), (true, 4), "the 4 isn't stored yet");
    drop(writing);
    let saved = |host: &Host| value(&mut host.storage.borrow_mut(), PLUGIN, "main").unwrap();
    assert_eq!(saved(&host), Some(3_i64.to_le_bytes().to_vec()));
    run(&mut host, &[node], 2);
    assert_eq!(row(&host, node), (true, 5));
    assert_eq!(saved(&host), Some(5_i64.to_le_bytes().to_vec()));
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

/// The lines the host wrote to the logs since the last look.
fn log(host: &Host) -> Vec<String> {
    let lines = host.logs().take().into_iter();
    lines.map(|line| line.message).collect()
}

#[test]
fn a_name_that_a_copy_couldnt_lock_is_locked_later() {
    let folder = empty_folder("claims-no-lock");
    let mut session = host(&folder);
    let node = add(&mut session, PACKAGE);
    run(&mut session, &[node], 4);
    let copy = folder.with_extension("copy");
    fs::create_dir_all(&copy).unwrap();
    let mut other = FileStorage::new(&copy, 1000);

    // With the lock on the folder, it has the names' locks at once.
    let mut locked = Stores::new(copy.clone(), StoresLock::shared(&copy).ok());
    locked.copy_claims(&session.storage.borrow());
    assert!(lock_claim(&mut other, PLUGIN, "main").is_none());
    drop(locked);

    let mut stores = Stores::new(copy.clone(), None);
    stores.copy_claims(&session.storage.borrow());
    assert!(lock_claim(&mut other, PLUGIN, "main").is_some());
    session.storage.borrow_mut().move_to(stores);
    assert_eq!(log(&session), [""; 0]);
    run(&mut session, &[node], 1);
    let expected = format!(
        "a name that one of the plugin's nodes claimed couldn't be locked in {}; until it is, a \
         process that can lock it there gets it too",
        copy.display()
    );
    assert_eq!(log(&session), [expected]);
    assert!(lock_claim(&mut other, PLUGIN, "main").is_none(), "locked");
    assert!(row(&session, node).0, "it went on");

    // If another process got the name first, the node loses it.
    let mut stores = Stores::new(copy.clone(), None);
    stores.copy_claims(&session.storage.borrow());
    drop(
        session
            .storage
            .borrow_mut()
            .switch_to(Stores::new(folder.clone(), None)),
    );
    let theirs = lock_claim(&mut other, PLUGIN, "main").unwrap();
    session.storage.borrow_mut().move_to(stores);
    run(&mut session, &[], 2);
    let lost = format!(
        "another process holds a name in {} that one of the plugin's nodes held, so the node lost \
         it",
        copy.display()
    );
    assert_eq!(log(&session).last(), Some(&lost));
    drop(theirs);
    assert!(lock_claim(&mut other, PLUGIN, "main").is_some());
    drop((session, other));
    for folder in [folder, copy] {
        fs::remove_dir_all(folder).unwrap();
    }
}
