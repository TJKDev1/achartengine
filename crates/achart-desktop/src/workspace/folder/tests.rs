use std::fs;

use achart_workspace::StoresFolder;

use super::{WORKSPACE_FILE, find_after, own_stores, unused_number};
use crate::locks::IN_USE_FILE;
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
