use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use achart_abi::ErrorKind;
use achart_host::{LockReason, StorageBackend as _};

use crate::locks::{
    Access, ClaimLock, IN_USE_FILE, LOCK_FILE, NoLock, Patience, WriteLock, lock_folder,
    where_possible,
};
use crate::tests::empty_folder;

use super::{FileStorage, STORE_FILE, Store, Stores, decode, encode, partial_files};

type Hook = Box<dyn FnMut(&Path)>;

thread_local! {
    /// What a test runs before each rename of a store file, given the plugin's folder.
    static BEFORE_RENAME: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

pub(super) fn before_rename(folder: &Path) {
    BEFORE_RENAME.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(folder);
        }
    });
}

/// Sets `key` in `plugin`'s store to `value`.
pub(crate) fn set(storage: &mut FileStorage, plugin: &str, key: &str, value: &[u8]) {
    storage.set(plugin, key.into(), value.to_vec()).unwrap();
}

/// Locks `name` in `plugin`'s store, or gives `None` if another process holds it.
pub(crate) fn lock_claim(storage: &mut FileStorage, plugin: &str, name: &str) -> Option<ClaimLock> {
    claim(storage, plugin, name).unwrap()
}

fn claim(
    storage: &mut FileStorage,
    plugin: &str,
    name: &str,
) -> Result<Option<ClaimLock>, achart_abi::HostError> {
    storage.lock_claim(plugin, name, LockReason::Claimed)
}

/// Locks `plugin`'s store in the stores folder `folder`, as another process that writes does.
/// Doesn't wait.
pub(crate) fn lock_store(folder: &Path, plugin: &str) -> Result<WriteLock, NoLock> {
    WriteLock::wait(folder, plugin, &mut Patience { pauses: 0 })
}

/// `plugin`'s value under `key`, for the tests of what keeps stores.
pub(crate) fn value(
    storage: &mut FileStorage,
    plugin: &str,
    key: &str,
) -> Result<Option<Vec<u8>>, achart_abi::HostError> {
    storage.get(plugin, key)
}

#[test]
fn a_store_reads_back_what_it_kept_after_the_app_restarts() {
    let folder = empty_folder("restart");
    let mut storage = FileStorage::new(&folder, 1000);
    storage.set("test.a", "b".into(), vec![2]).unwrap();
    storage.set("test.a", "a".into(), vec![1]).unwrap();
    storage.set("test.a", "gone".into(), vec![9]).unwrap();
    storage.delete("test.a", "gone").unwrap();
    storage.set("test.other", "a".into(), vec![7]).unwrap();

    let mut restarted = FileStorage::new(&folder, 1000);
    assert_eq!(
        restarted.keys("test.a").unwrap(),
        ["a", "b"],
        "keys in byte order"
    );
    assert_eq!(
        restarted.get("test.a", "a").unwrap(),
        Some(vec![1]),
        "a's value"
    );
    assert_eq!(
        restarted.get("test.a", "gone").unwrap(),
        None,
        "a deleted key"
    );
    assert_eq!(
        restarted.get("test.other", "a").unwrap(),
        Some(vec![7]),
        "another plugin's store"
    );
    assert!(
        folder.join("test.a").join(STORE_FILE).is_file(),
        "one file per plugin"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn keys_with_slashes_and_dots_stay_inside_the_store() {
    let folder = empty_folder("keys");
    let mut storage = FileStorage::new(&folder, 1000);
    for key in ["../escape", "a/b", "..", "nul\0"] {
        storage.set("test.a", key.into(), vec![1]).unwrap();
    }
    let mut restarted = FileStorage::new(&folder, 1000);
    assert_eq!(
        restarted.keys("test.a").unwrap(),
        ["..", "../escape", "a/b", "nul\0"],
        "keys"
    );
    let entries: Vec<_> = fs::read_dir(folder.join("test.a")).unwrap().collect();
    assert_eq!(entries.len(), 1, "the store file alone, no file per key");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_set_past_the_quota_fails_and_changes_nothing() {
    let folder = empty_folder("quota");
    // "key" and 7 bytes fill a store of 10 bytes exactly.
    let mut storage = FileStorage::new(&folder, 10);
    storage.set("test.a", "key".into(), vec![0; 7]).unwrap();
    // Replacing a value counts the new one in place of the old.
    storage.set("test.a", "key".into(), vec![1; 7]).unwrap();
    let error = storage.set("test.a", "k".into(), vec![0]).unwrap_err();
    assert_eq!(error.kind, ErrorKind::TooLarge, "past the quota");
    assert_eq!(
        error.message, "storing 2 bytes would make the store 12 bytes, past its quota of 10",
        "the message"
    );
    let error = storage.set("test.a", "key".into(), vec![0; 8]).unwrap_err();
    assert_eq!(
        error.kind,
        ErrorKind::TooLarge,
        "a bigger value past the quota"
    );

    let mut restarted = FileStorage::new(&folder, 10);
    assert_eq!(
        restarted.keys("test.a").unwrap(),
        ["key"],
        "nothing was added"
    );
    assert_eq!(
        restarted.get("test.a", "key").unwrap(),
        Some(vec![1; 7]),
        "the value kept"
    );
    // A delete frees its bytes for the next set.
    restarted.delete("test.a", "key").unwrap();
    restarted.set("test.a", "other".into(), vec![0; 5]).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_damaged_store_fails_every_call_and_is_left_alone() {
    let folder = empty_folder("damaged");
    fs::create_dir_all(folder.join("test.a")).unwrap();
    let path = folder.join("test.a").join(STORE_FILE);
    fs::write(&path, b"not a store").unwrap();

    let mut storage = FileStorage::new(&folder, 1000);
    let error = storage.get("test.a", "a").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Failed, "a get");
    assert_eq!(
        error.message,
        format!("{} is damaged", path.display()),
        "the message"
    );
    assert!(storage.set("test.a", "a".into(), vec![1]).is_err(), "a set");
    assert!(storage.delete("test.a", "a").is_err(), "a delete");
    assert!(storage.keys("test.a").is_err(), "a keys");
    assert_eq!(
        fs::read(&path).unwrap(),
        b"not a store",
        "the file is untouched"
    );
    // Other plugins' stores still work.
    storage.set("test.b", "a".into(), vec![1]).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_id_that_cant_name_a_folder_is_refused() {
    let folder = empty_folder("ids");
    let mut storage = FileStorage::new(&folder, 1000);
    let windows = [
        "a.", "a..", "con", "nul", "aux.b", "prn.b.c", "com1", "lpt9.b",
    ];
    for plugin in ["..", ".", "", "a/b", "a\\b", "Upper"]
        .into_iter()
        .chain(windows)
    {
        let error = storage.set(plugin, "a".into(), vec![1]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Failed, "{plugin:?}");
        assert_eq!(
            error.message,
            format!("`{plugin}` can't name a folder"),
            "{plugin:?}"
        );
        assert!(storage.get(plugin, "a").is_err(), "a get with {plugin:?}");
    }
    assert!(!folder.exists(), "nothing was written");
}

#[test]
fn ids_that_only_look_like_windows_devices_name_folders() {
    let folder = empty_folder("near-devices");
    let mut storage = FileStorage::new(&folder, 1000);
    for plugin in ["console", "com", "com10", "comx", "b.con", "a.b", "nul-a"] {
        storage.set(plugin, "a".into(), vec![1]).unwrap();
        assert!(folder.join(plugin).join("store").is_file(), "{plugin:?}");
    }
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_store_that_cant_be_read_fails_instead_of_starting_empty() {
    let folder = empty_folder("unreadable");
    // A folder where the store file should be: reading it fails, but not with NotFound.
    let path = folder.join("test.a").join(STORE_FILE);
    fs::create_dir_all(&path).unwrap();
    let mut storage = FileStorage::new(&folder, 1000);
    let error = storage.get("test.a", "a").unwrap_err();
    assert_eq!(error.kind, ErrorKind::Failed, "a get");
    assert!(
        error
            .message
            .starts_with(&format!("couldn't read {}: ", path.display())),
        "the message: {}",
        error.message
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn deleting_a_missing_key_writes_nothing() {
    let folder = empty_folder("delete-missing");
    let mut storage = FileStorage::new(&folder, 1000);
    storage.delete("test.a", "a").unwrap();
    assert!(!folder.exists(), "no store file for an empty store");
    assert_eq!(storage.folder(), folder, "the folder");
}

#[test]
fn store_files_decode_to_what_was_encoded() {
    let mut store = Store::default();
    store.values.insert("a".into(), vec![1, 2]);
    store.values.insert("bc".into(), Vec::new());
    store.bytes = 5;
    let bytes = encode(&store).unwrap();
    assert_eq!(
        bytes,
        [
            b"ACHS".as_slice(),
            &[1],
            &[1, 0, 0, 0, b'a'],
            &[2, 0, 0, 0, 1, 2],
            &[2, 0, 0, 0, b'b', b'c'],
            &[0, 0, 0, 0],
        ]
        .concat(),
        "the layout"
    );
    assert_eq!(decode(&bytes), Some(store), "round trip");
    assert_eq!(
        decode(b"ACHS\x01"),
        Some(Store::default()),
        "an empty store"
    );
}

#[test]
fn damaged_store_files_dont_decode() {
    let one = [b"ACHS\x01".as_slice(), &[1, 0, 0, 0, b'b', 0, 0, 0, 0]].concat();
    let cases: [(&str, Vec<u8>); 7] = [
        ("empty", Vec::new()),
        ("wrong start", b"ACHX\x01".to_vec()),
        ("newer version", b"ACHS\x02".to_vec()),
        (
            "cut in a length",
            [b"ACHS\x01".as_slice(), &[1, 0]].concat(),
        ),
        (
            "cut in a key",
            [b"ACHS\x01".as_slice(), &[2, 0, 0, 0, b'a']].concat(),
        ),
        (
            "a key without a value",
            [b"ACHS\x01".as_slice(), &[1, 0, 0, 0, b'a']].concat(),
        ),
        (
            "a key that isn't UTF-8",
            [b"ACHS\x01".as_slice(), &[1, 0, 0, 0, 0xff, 0, 0, 0, 0]].concat(),
        ),
    ];
    for (case, bytes) in cases {
        assert_eq!(decode(&bytes), None, "{case}");
    }
    assert!(decode(&one).is_some(), "one entry decodes");
    let twice = [one.as_slice(), &[1, 0, 0, 0, b'b', 0, 0, 0, 0]].concat();
    assert_eq!(decode(&twice), None, "a repeated key");
    let backwards = [one.as_slice(), &[1, 0, 0, 0, b'a', 0, 0, 0, 0]].concat();
    assert_eq!(decode(&backwards), None, "keys out of order");
}

#[test]
fn clear_removes_one_plugins_store_from_memory_and_disk() {
    let folder = empty_folder("clear");
    let mut storage = FileStorage::new(&folder, 1000);
    storage.set("test.a", "k".into(), vec![1, 2]).unwrap();
    storage.set("test.b", "k".into(), vec![3, 4]).unwrap();
    let partial = folder.join("test.a").join("store.partial.5e");
    fs::write(&partial, b"leftover").unwrap();

    storage.clear("test.a").unwrap();
    storage.clear("test.missing").unwrap();

    assert_eq!(
        storage.keys("test.a").unwrap(),
        Vec::<String>::new(),
        "memory cleared"
    );
    assert_eq!(storage.get("test.a", "k").unwrap(), None, "key gone");
    assert!(
        !folder.join("test.a").join(STORE_FILE).exists(),
        "store file removed"
    );
    assert!(!partial.exists(), "partial file removed");
    assert_eq!(
        storage.get("test.b", "k").unwrap(),
        Some(vec![3, 4]),
        "other plugins stay intact"
    );

    let mut restarted = FileStorage::new(&folder, 1000);
    assert_eq!(
        restarted.keys("test.a").unwrap(),
        Vec::<String>::new(),
        "still empty after restart"
    );
    assert_eq!(
        restarted.get("test.b", "k").unwrap(),
        Some(vec![3, 4]),
        "other plugin persists"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_failed_clear_blocks_reads_until_cleared_cleanly() {
    let folder = empty_folder("clear-fail");
    let path = folder.join("test.a").join(STORE_FILE);
    fs::create_dir_all(&path).unwrap();
    let mut storage = FileStorage::new(&folder, 1000);

    let clear_error = storage.clear("test.a").unwrap_err();
    assert_eq!(clear_error.kind, ErrorKind::Failed, "clear reports failure");
    assert!(
        clear_error
            .message
            .starts_with(&format!("couldn't remove {}: ", path.display())),
        "unexpected clear error: {}",
        clear_error.message
    );
    let error = storage.get("test.a", "k").unwrap_err();
    assert_eq!(error, clear_error, "clear failure also blocks reads");

    fs::remove_dir(&path).unwrap();
    storage.clear("test.a").unwrap();
    assert_eq!(
        storage.get("test.a", "k").unwrap(),
        None,
        "a clean clear lifts the block"
    );

    // Switching folders also forgets any earlier clear failure from the old folder.
    fs::create_dir_all(&path).unwrap();
    assert!(storage.clear("test.a").is_err(), "clear fails again");
    assert!(storage.get("test.a", "k").is_err(), "blocked again");
    let other = empty_folder("clear-switch");
    let _old = storage.switch_to(Stores::new(other.clone(), None));
    assert_eq!(
        storage.get("test.a", "k").unwrap(),
        None,
        "the new folder starts clean"
    );
    assert!(!other.exists(), "reading an empty folder writes nothing");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn only_a_workspaces_stores_folder_gets_lock_files() {
    let folder = empty_folder("lock-files");
    for (name, locked) in [("catalogs", false), ("plugins", true), ("stores-2", true)] {
        let mut storage = FileStorage::new(folder.join(name), 1000);
        storage.set("test.a", "k".into(), vec![1]).unwrap();
        let in_use = folder.join(name).join(IN_USE_FILE);
        assert_eq!(in_use.exists(), locked, "{name}");
        let workspace = folder.join(LOCK_FILE);
        assert_eq!(workspace.exists(), locked, "{name}");
    }
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn only_folders_named_after_plugins_hold_stores() {
    let folder = empty_folder("plugin-folders");
    // A file with a plugin's name, and a folder no plugin could have, with a store file in it.
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("test.file"), "mine").unwrap();
    for name in ["test.b", "test.a", "My notes"] {
        fs::create_dir(folder.join(name)).unwrap();
        fs::write(folder.join(name).join(STORE_FILE), super::MAGIC).unwrap();
    }
    let folders = super::plugin_folders(&folder).unwrap();
    assert_eq!(folders, [folder.join("test.a"), folder.join("test.b")]);
    let with_store: Vec<String> = super::plugins_with_stores(&folder)
        .unwrap()
        .into_iter()
        .collect();
    assert_eq!(with_store, ["test.a", "test.b"]);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_read_locks_a_workspaces_stores_only_if_they_are_there() {
    let folder = empty_folder("lock-on-read");
    for name in ["catalogs", "plugins"] {
        fs::create_dir_all(folder.join(name)).unwrap();
    }
    let read = |name: &str| {
        let mut storage = FileStorage::new(folder.join(name), 1000);
        assert_eq!(storage.get("test.a", "k").unwrap(), None);
    };
    let exists = |path: &str| folder.join(path).exists();
    read("stores-1");
    assert!(!exists("stores-1"), "a read makes no folder");
    assert!(!exists(LOCK_FILE), "and has none to lock");
    read("catalogs");
    assert!(!exists("catalogs/in use"), "not a workspace's stores");
    assert!(!exists(LOCK_FILE), "nor the workspace's lock");
    read("plugins");
    assert!(exists("plugins/in use") && exists(LOCK_FILE));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_store_no_save_keeps_whole_starts_again_when_its_folder_goes() {
    let folder = empty_folder("untracked");
    let mut storage = FileStorage::new(&folder, 1000);
    storage.set("test.a", "k".into(), vec![1]).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(storage.get("test.b", "k").unwrap(), None);
    storage.set("test.a", "l".into(), vec![2]).unwrap();
    storage.set("test.b", "k".into(), vec![3]).unwrap();
    // One that found its stores there doesn't miss them either.
    let mut restarted = FileStorage::new(&folder, 1000);
    assert_eq!(restarted.keys("test.a").unwrap(), ["k", "l"]);
    fs::remove_dir_all(&folder).unwrap();
    assert_eq!(restarted.get("test.b", "k").unwrap(), None);
    restarted.set("test.b", "k".into(), vec![4]).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}

/// Two processes with the stores of one workspace open.
fn two_processes(test: &str) -> (PathBuf, FileStorage, FileStorage) {
    let workspace = empty_folder(test);
    let stores = workspace.join("plugins");
    let ours = FileStorage::new(&stores, 100);
    (workspace, ours, FileStorage::new(&stores, 100))
}

#[test]
fn a_write_keeps_what_another_process_wrote() {
    let (workspace, mut ours, mut theirs) = two_processes("two-processes");
    ours.set("test.a", "ours".into(), vec![1]).unwrap();
    theirs.set("test.a", "theirs".into(), vec![1]).unwrap();
    // Each now holds a store in memory that the other's write made old.
    ours.set("test.a", "ours".into(), vec![2]).unwrap();
    assert_eq!(ours.get("test.a", "theirs").unwrap(), Some(vec![1]));
    theirs.delete("test.a", "theirs").unwrap();
    assert_eq!(theirs.get("test.a", "ours").unwrap(), Some(vec![2]));
    ours.delete("test.a", "missing").unwrap();
    assert_eq!(ours.keys("test.a").unwrap(), ["ours"]);
    // A key this process never saw, and a quota that the other filled.
    theirs.set("test.a", "new".into(), vec![0; 90]).unwrap();
    let full = ours.set("test.a", "more".into(), vec![0; 10]).unwrap_err();
    assert_eq!(full.kind, ErrorKind::TooLarge);
    ours.delete("test.a", "new").unwrap();
    ours.set("test.a", "more".into(), vec![0; 10]).unwrap();
    let mut fresh = FileStorage::new(ours.folder(), 100);
    assert_eq!(fresh.keys("test.a").unwrap(), ["more", "ours"]);
    drop((ours, theirs, fresh));
    fs::remove_dir_all(workspace).unwrap();
}

/// A save of a workspace on another thread, which holds the lock until the test ends it. It gives up
/// after 10 seconds, so a call that waits for it fails the test instead of hanging it.
struct SaveElsewhere {
    end: mpsc::Sender<()>,
    thread: thread::JoinHandle<bool>,
}

impl SaveElsewhere {
    /// Starts one and waits until it has the lock.
    fn start(workspace: &Path) -> Self {
        let (end, ended) = mpsc::channel();
        let (locked, is_locked) = mpsc::channel();
        let workspace = workspace.to_owned();
        let thread = thread::spawn(move || {
            let lock = lock_folder(&workspace, Access::Save).unwrap();
            locked.send(()).unwrap();
            let held = ended.recv_timeout(Duration::from_secs(10)).is_ok();
            drop(lock);
            held
        });
        is_locked.recv().unwrap();
        Self { end, thread }
    }

    /// Ends it, and returns whether it still held the lock.
    fn end(self) -> bool {
        // Nobody listens if it gave up, which its answer says.
        let _gave_up = self.end.send(());
        self.thread.join().unwrap()
    }
}

#[test]
fn a_write_that_another_process_keeps_waiting_fails() {
    let (workspace, mut ours, mut theirs) = two_processes("write-waits");
    ours.set("test.a", "k".into(), vec![1]).unwrap();
    let writing = lock_store(ours.folder(), "test.a").unwrap();
    let store = ours.folder().join("test.a");
    let message = format!(
        "couldn't lock {}: another process is writing it",
        store.display()
    );
    for refused in [
        theirs.set("test.a", "k".into(), vec![2]),
        theirs.delete("test.a", "k"),
        theirs.clear("test.a"),
    ] {
        let error = refused.unwrap_err();
        assert_eq!((error.kind, &error.message), (ErrorKind::Failed, &message));
        assert_eq!(theirs.patience.pauses, 0, "the first waited for all");
    }
    assert!(store.join(STORE_FILE).exists());
    theirs.set("test.b", "k".into(), vec![2]).unwrap();
    theirs.start_step();
    assert_eq!(theirs.patience.pauses, 25, "for the next step");
    drop(writing);
    // Once the folder is marked as in use, a save in another process doesn't hold a write up.
    assert!(!theirs.needs_lock(), "it is marked");
    let save = SaveElsewhere::start(&workspace);
    theirs.clear("test.a").unwrap();
    theirs.set("test.a", "k".into(), vec![4]).unwrap();
    assert_eq!(theirs.get("test.a", "k").unwrap(), Some(vec![4]));
    assert!(save.end(), "a call waited until the save gave up");
    drop((ours, theirs));
    fs::remove_dir_all(workspace).unwrap();
}

#[test]
fn a_store_stays_locked_until_its_new_file_is_in_place() {
    let (workspace, mut ours, _theirs) = two_processes("locked-until-rename");
    let renames = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = std::rc::Rc::clone(&renames);
    BEFORE_RENAME.set(Some(Box::new(move |store| {
        let lock = lock_store(store.parent().unwrap(), "test.a");
        assert!(matches!(lock, Err(NoLock::Taken)), "free too early");
        seen.set(seen.get() + 1);
    })));
    ours.set("test.a", "k".into(), vec![1]).unwrap();
    ours.delete("test.a", "k").unwrap();
    BEFORE_RENAME.set(None);
    assert_eq!(renames.get(), 2);
    assert!(lock_store(ours.folder(), "test.a").is_ok(), "free after it");
    drop(ours);
    fs::remove_dir_all(workspace).unwrap();
}

#[test]
fn a_write_cut_short_leaves_the_old_store() {
    let (workspace, mut ours, mut theirs) = two_processes("cut-short");
    assert_ne!(ours.partial, theirs.partial);
    ours.set("test.a", "k".into(), vec![1]).unwrap();
    // What a process that ends in the middle of a write leaves.
    let partial = ours.folder().join("test.a").join("store.partial.5e");
    fs::write(&partial, b"ACHS\x01\x01\0\0\0k\x09").unwrap();
    assert_eq!(theirs.get("test.a", "k").unwrap(), Some(vec![1]));
    theirs.set("test.a", "l".into(), vec![2]).unwrap();
    assert!(!partial.exists(), "its first write there removes it");
    ours.set("test.a", "m".into(), vec![3]).unwrap();
    assert_eq!(ours.keys("test.a").unwrap(), ["k", "l", "m"]);
    let files = fs::read_dir(ours.folder().join("test.a")).unwrap();
    assert_eq!(files.count(), 1, "only the store");
    drop((ours, theirs));
    fs::remove_dir_all(workspace).unwrap();
}

#[test]
fn a_store_that_is_damaged_after_a_process_read_it_is_written_again() {
    let (workspace, mut ours, mut theirs) = two_processes("damaged-since");
    ours.set("test.a", "k".into(), vec![1]).unwrap();
    let store = ours.folder().join("test.a").join(STORE_FILE);
    fs::write(&store, b"ACHS\x01\x01\0").unwrap();
    let message = format!("{} is damaged", store.display());
    let error = theirs.set("test.a", "l".into(), vec![2]).unwrap_err();
    assert_eq!(error.message, message, "it never read it whole");
    ours.set("test.a", "m".into(), vec![3]).unwrap();
    let note = format!("{message} since it was last read, so the next write replaces it");
    let note = note.replace("is damaged", "was damaged");
    assert_eq!(
        Vec::from_iter(ours.start_step()),
        [("test.a".to_owned(), note)]
    );
    assert_eq!(ours.start_step().len(), 0, "once");
    assert_eq!(theirs.keys("test.a").unwrap(), ["k", "m"]);

    // Damaged again, it may be from after what this process last read, so nobody gets a name.
    fs::write(&store, b"ACHS\x01\x01\0").unwrap();
    let error = claim(&mut theirs, "test.a", "main").unwrap_err();
    assert_eq!(error.message, message);
    assert_eq!(theirs.start_step().len(), 0);
    let held = theirs.lock_claim("test.a", "main", LockReason::Missing);
    assert!(held.unwrap().is_some(), "a node that holds it goes on");
    assert_eq!(theirs.start_step().len(), 1);

    fs::remove_file(&store).unwrap();
    fs::create_dir(&store).unwrap();
    let error = ours.set("test.a", "n".into(), vec![4]).unwrap_err();
    assert!(error.message.starts_with("couldn't read"), "{error:?}");
    drop((ours, theirs));
    fs::remove_dir_all(workspace).unwrap();
}

#[test]
fn a_store_from_a_newer_build_stays_as_it_is() {
    let (workspace, mut ours, _theirs) = two_processes("newer-format");
    ours.set("test.a", "k".into(), vec![1]).unwrap();
    let store = ours.folder().join("test.a").join(STORE_FILE);
    let newer = b"ACHS\x02 in another format";
    fs::write(&store, newer).unwrap();
    let message = format!("{} is from a newer version of the app", store.display());
    let failed = |result: Result<(), achart_abi::HostError>| {
        let error = result.unwrap_err();
        assert_eq!((error.kind, &error.message), (ErrorKind::Failed, &message));
    };
    failed(ours.set("test.a", "k".into(), vec![2]));
    failed(ours.delete("test.a", "k"));
    failed(ours.get("test.a", "k").map(drop));
    assert_eq!(ours.start_step().len(), 0, "it isn't damaged");
    assert_eq!(fs::read(&store).unwrap(), newer);
    drop(ours);
    fs::remove_dir_all(workspace).unwrap();
}

/// A folder in the place of each lock file can't be locked, as no file on some network shares can.
#[test]
fn stores_work_where_nothing_can_be_locked_and_claims_fail() {
    let (workspace, mut ours, mut theirs) = two_processes("no-locks");
    let stores = workspace.join("plugins");
    for name in [IN_USE_FILE, "write test.a", "claim test.a 6b"] {
        fs::create_dir_all(stores.join(name)).unwrap();
    }
    fs::create_dir(workspace.join(LOCK_FILE)).unwrap();
    fs::create_dir(stores.join("test.a")).unwrap();
    let partial = stores.join("test.a").join("store.partial.5e");
    fs::write(&partial, b"ACHS").unwrap();
    assert!(
        where_possible(lock_store(&stores, "test.a"))
            .unwrap()
            .is_none()
    );
    ours.set("test.a", "ours".into(), vec![1]).unwrap();
    theirs.set("test.a", "theirs".into(), vec![2]).unwrap();
    ours.set("test.a", "ours".into(), vec![3]).unwrap();
    assert_eq!(ours.keys("test.a").unwrap(), ["ours", "theirs"]);
    assert!(partial.exists(), "another process may be writing it");
    // A name whose own file could be locked fails too, since a save could delete that file.
    for name in ["k", "l"] {
        let error = claim(&mut ours, "test.a", name).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Failed);
        assert!(error.message.contains("couldn't lock a name"), "{error:?}");
    }
    fs::remove_dir(stores.join(IN_USE_FILE)).unwrap();
    assert!(claim(&mut ours, "test.a", "k").is_err(), "not its own");
    assert!(claim(&mut ours, "test.a", "l").unwrap().is_some());
    drop((ours, theirs));
    fs::remove_dir_all(workspace).unwrap();
}

/// Before its first save, an app may keep its stores in a folder that isn't named like one of a
/// workspace's.
#[test]
fn a_name_is_claimed_in_any_stores_folder() {
    let folder = empty_folder("unsaved");
    let mut ours = FileStorage::new(&folder, 100);
    let mut theirs = FileStorage::new(&folder, 100);
    let held = claim(&mut ours, "test.a", "k").unwrap();
    assert!(held.is_some() && folder.join(IN_USE_FILE).exists());
    assert!(claim(&mut theirs, "test.a", "k").unwrap().is_none());
    drop(held);
    assert!(claim(&mut theirs, "test.a", "k").unwrap().is_some());
    drop((ours, theirs));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn clearing_a_store_that_isnt_there_makes_no_folder() {
    let folder = empty_folder("clear-nothing");
    let mut storage = FileStorage::new(folder.join("plugins"), 100);
    storage.clear("test.a").unwrap();
    assert!(!folder.exists());
}

#[test]
fn a_folder_that_cant_be_read_isnt_one_without_partial_files() {
    let folder = empty_folder("storage-partial-files");
    assert!(partial_files(&folder).unwrap().is_empty());
    fs::write(&folder, b"a file in its place").unwrap();
    assert!(partial_files(&folder).is_err());
    fs::remove_file(folder).unwrap();
}
