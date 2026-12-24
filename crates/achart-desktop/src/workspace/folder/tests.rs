use std::fs;

use achart_workspace::StoresFolder;

use super::{WORKSPACE_FILE, find_after, holds_only_stores, own_stores, unused_number};
use crate::locks::IN_USE_FILE;
use crate::storage::FileStorage;
use crate::storage::tests::{lock_claim, set};
use crate::tests::empty_folder;

fn file(stores: &str) -> String {
    let workspace = achart_workspace::Workspace {
        graph: achart_core::SavedGraph::default(),
        windows: Vec::new(),
        shells: std::collections::BTreeMap::new(),
        stores: StoresFolder::from_name(stores).unwrap(),
    };
    workspace.to_json()
}

#[test]
fn an_open_follows_a_save_made_after_its_first_read() {
    let folder = empty_folder("folder-find");
    for stores in ["plugins", "stores-1"] {
        fs::create_dir_all(folder.join(stores)).unwrap();
    }
    let path = folder.join(WORKSPACE_FILE);
    fs::write(&path, file("plugins")).unwrap();
    let new = file("stores-1");
    let found = find_after(&folder, || fs::write(&path, &new).unwrap()).unwrap();
    assert_eq!(found.text, new);
    assert_eq!(found.read.workspace.stores, StoresFolder::Numbered(1));
    assert_eq!(found.stores.folder, folder.join("stores-1"));
    assert!(found.stores.lock.is_some());
    assert!(folder.join("stores-1").join(IN_USE_FILE).is_file());
    assert!(!folder.join("plugins").join(IN_USE_FILE).exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_new_number_is_above_every_folder_and_every_file_that_names_one() {
    let folder = empty_folder("folder-numbers");
    fs::create_dir_all(&folder).unwrap();
    let next = || unused_number(&folder).unwrap();
    assert_eq!(next(), 1);
    for name in ["plugins", "stores-4", "stores-05", "my-stores-9"] {
        fs::create_dir(folder.join(name)).unwrap();
    }
    assert_eq!(next(), 5);
    // The folder a file names may be gone.
    fs::write(folder.join(WORKSPACE_FILE), file("stores-6")).unwrap();
    assert_eq!(next(), 7);
    let backup = folder.join("workspace.achart.sma-v1.json");
    fs::write(backup, file("stores-8")).unwrap();
    assert_eq!(next(), 9);
    fs::write(folder.join("workspace.notes.json"), "mine").unwrap();
    fs::write(folder.join("old.json"), file("stores-20")).unwrap();
    assert_eq!(next(), 9, "other files don't count");
    fs::create_dir(folder.join(format!("stores-{}", u32::MAX))).unwrap();
    assert!(unused_number(&folder).is_err());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn only_a_stores_folder_directly_in_the_workspace_is_its_own() {
    let folder = empty_folder("folder-own");
    let other = empty_folder("folder-own-other");
    fs::create_dir_all(folder.join("deep")).unwrap();
    fs::create_dir_all(&other).unwrap();
    let own = |path: std::path::PathBuf| own_stores(&folder, &path);
    // It counts before it exists: a new workspace has no store yet.
    assert_eq!(own(folder.join("plugins")), Some(StoresFolder::Plugins));
    assert_eq!(
        own(folder.join("deep").join("..").join("stores-3")),
        Some(StoresFolder::Numbered(3))
    );
    assert_eq!(own(folder.join("unsaved")), None);
    assert_eq!(own(folder.join("deep").join("plugins")), None);
    assert_eq!(own(other.join("plugins")), None);
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(other).unwrap();
}

#[test]
fn only_what_a_save_deletes_counts_as_stores() {
    let folder = empty_folder("folder-only-stores");
    assert!(holds_only_stores(&folder).is_err(), "nothing there");
    let stores = folder.join("plugins");
    fs::create_dir_all(&stores).unwrap();
    assert!(holds_only_stores(&stores).unwrap(), "an empty folder");
    let mut storage = FileStorage::new(&stores, 100);
    set(&mut storage, "test.a", "k", &[1]);
    let held = lock_claim(&mut storage, "test.a", "main").unwrap();
    fs::write(stores.join("test.a").join("store.partial.5e"), b"AC").unwrap();
    assert!(holds_only_stores(&stores).unwrap(), "all that can be there");
    drop((held, storage));

    for other in [
        "notes.txt",
        "test.b",
        "write test.a/x",
        "claim test.b 6b",
        "test.a/notes",
        "test.a/store.partial.6f",
        "My Copy/store",
    ] {
        let path = stores.join(other);
        let parent = path.parent().unwrap();
        let is_new = !parent.exists();
        if parent.is_file() {
            // A folder in the place of a lock file.
            fs::remove_file(parent).unwrap();
        }
        fs::create_dir_all(parent).unwrap();
        fs::write(&path, b"theirs").unwrap();
        assert!(!holds_only_stores(&stores).unwrap(), "{other}");
        fs::remove_file(&path).unwrap();
        if is_new || other.starts_with("write") {
            fs::remove_dir(parent).unwrap();
        }
        assert!(holds_only_stores(&stores).unwrap(), "without {other}");
    }
    // An empty file or one with a store's bytes can be a store that a crash cut short, so only
    // its name tells that it is somebody else's.
    let store = fs::read(stores.join("test.a").join("store")).unwrap();
    for name in ["notes.txt", "store.bak", "store.part", "my store"] {
        let path = stores.join("test.a").join(name);
        for bytes in [&b""[..], &store] {
            fs::write(&path, bytes).unwrap();
            let only_stores = holds_only_stores(&stores).unwrap();
            assert!(!only_stores, "{name} with {} bytes", bytes.len());
        }
        fs::remove_file(path).unwrap();
    }
    assert!(holds_only_stores(&stores).unwrap(), "all of them are gone");

    let in_use = stores.join(IN_USE_FILE);
    fs::remove_file(&in_use).unwrap();
    fs::create_dir(&in_use).unwrap();
    assert!(!holds_only_stores(&stores).unwrap(), "no file of ours");
    fs::remove_dir(&in_use).unwrap();
    #[cfg(unix)]
    {
        let link = folder.join("link");
        std::os::unix::fs::symlink(&stores, &link).unwrap();
        assert!(!holds_only_stores(&link).unwrap(), "a link");
    }
    fs::remove_dir_all(folder).unwrap();
}
