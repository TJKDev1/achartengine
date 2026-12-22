use std::fs;

use achart_workspace::StoresFolder;

use super::{
    Access, LOCK_FILE, WORKSPACE_FILE, find_after, lock_folder, own_stores, unused_number,
};
use crate::storage::IN_USE_FILE;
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
    assert_eq!(found.stores, folder.join("stores-1"));
    assert!(found.lock.is_some());
    assert!(folder.join("stores-1").join(IN_USE_FILE).is_file());
    assert!(!folder.join("plugins").join(IN_USE_FILE).exists());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_new_number_is_above_every_folder_and_the_file() {
    let folder = empty_folder("folder-numbers");
    fs::create_dir_all(&folder).unwrap();
    assert_eq!(unused_number(&folder, None).unwrap(), 1);
    assert_eq!(
        unused_number(&folder, Some(StoresFolder::Plugins)).unwrap(),
        1
    );
    fs::create_dir(folder.join("stores-4")).unwrap();
    fs::create_dir(folder.join("stores-05")).unwrap();
    assert_eq!(unused_number(&folder, None).unwrap(), 5);
    // The folder the file names may be gone while a backup of the file still names it.
    let named = Some(StoresFolder::Numbered(9));
    assert_eq!(unused_number(&folder, named).unwrap(), 10);
    fs::create_dir(folder.join(format!("stores-{}", u32::MAX))).unwrap();
    assert!(unused_number(&folder, None).is_err());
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
fn one_save_locks_the_folder_alone_and_opens_share_it() {
    let folder = empty_folder("folder-lock");
    fs::create_dir_all(&folder).unwrap();
    let open = lock_folder(&folder, Access::Open).unwrap();
    let other = fs::File::open(folder.join(LOCK_FILE)).unwrap();
    assert!(other.try_lock_shared().is_ok(), "a second open");
    other.unlock().unwrap();
    assert!(other.try_lock().is_err(), "no save during an open");
    drop(open);
    let save = lock_folder(&folder, Access::Save).unwrap();
    assert!(other.try_lock_shared().is_err(), "no open during a save");
    drop(save);
    assert!(other.try_lock().is_ok(), "free again");
    assert!(
        lock_folder(&folder.join("missing"), Access::Open).is_none(),
        "no lock file can be made"
    );
    drop(other);
    fs::remove_dir_all(folder).unwrap();
}
