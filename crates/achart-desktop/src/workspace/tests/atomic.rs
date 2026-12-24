//! A save stopped at each of its steps leaves the whole old workspace or the whole new one
//! (#246, ADR 0096).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use achart_core::WindowId;
use achart_workspace::{StoresFolder, Workspace};

use super::{PLUGINS_FOLDER, WORKSPACE_FILE, WorkspaceError, empty_folder, reopening_host};
use crate::Host;
use crate::disk::fault::Fault;
use crate::locks::{IN_USE_FILE, LOCK_FILE};

/// What tells the workspaces apart: the graph's windows, and a value in each of two stores.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Contents {
    window: u64,
    shared: Option<Vec<u8>>,
    /// In the store of a plugin the other workspace has none of.
    own: Option<Vec<u8>>,
}

/// A host with no plugin and stores in `stores`. The stores take any plugin's id.
fn host_at(stores: &Path) -> Host {
    reopening_host(stores, &[])
}

/// Puts window `window` in the graph, and a value made of it in the stores of `test.shared` and
/// `test.own<window>`.
fn fill(host: &mut Host, window: u64) {
    assert!(host.graph_mut().add_window(WindowId(window)));
    let value = vec![u8::try_from(window).unwrap(); 50];
    for plugin in ["test.shared", &format!("test.own{window}")] {
        set(host, plugin, value.clone());
    }
}

fn set(host: &Host, plugin: &str, value: Vec<u8>) {
    host.storage
        .borrow_mut()
        .set(plugin, "k".into(), value)
        .unwrap();
}

fn get(host: &Host, plugin: &str) -> Option<Vec<u8>> {
    crate::storage::tests::value(&mut host.storage.borrow_mut(), plugin, "k").unwrap()
}

fn whole(window: u64) -> Contents {
    let value = Some(vec![u8::try_from(window).unwrap(); 50]);
    Contents {
        window,
        shared: value.clone(),
        own: value,
    }
}

/// What a fresh process finds in `folder`, or `None` if there is no workspace.
fn opened(folder: &Path) -> Option<Contents> {
    if !folder.join(WORKSPACE_FILE).exists() {
        return None;
    }
    let mut host = host_at(&folder.with_extension("reader"));
    let opened = host.open_workspace(folder).unwrap();
    assert_eq!(opened.missing_stores, None);
    let windows: BTreeSet<WindowId> = host.graph().save().windows;
    let window = windows.iter().next().unwrap().0;
    Some(Contents {
        window,
        shared: get(&host, "test.shared"),
        own: get(&host, &format!("test.own{window}")),
    })
}

/// The names in `folder` that belong to a workspace, without the lock file.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != LOCK_FILE)
        .collect();
    names.sort();
    names
}

/// Rewrites the file in `folder` as an engine from before version 9 wrote it.
fn as_version_8(folder: &Path) {
    let path = folder.join(WORKSPACE_FILE);
    let text = fs::read_to_string(&path).unwrap();
    let old = text
        .replacen("\"version\": 10", "\"version\": 8", 1)
        .replacen("  \"stores\": \"plugins\",\n", "", 1);
    assert!(!old.contains("\"stores\""), "{old}");
    fs::write(path, old).unwrap();
}

/// What is in the folder a save replaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Before {
    Nothing,
    Version8,
    /// Version 8 without a store, so `plugins` is free but belongs to the old file.
    Version8NoStores,
    Plugins,
    Numbered,
}

/// Makes `folder` hold workspace 1, or nothing.
fn make_old(before: Before, folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    if before == Before::Nothing {
        return;
    }
    let mut host = host_at(&folder.join(PLUGINS_FOLDER));
    if before == Before::Version8NoStores {
        assert!(host.graph_mut().add_window(WindowId(1)));
    } else {
        fill(&mut host, 1);
    }
    host.save_workspace(folder, &[]).unwrap();
    match before {
        Before::Version8 | Before::Version8NoStores => as_version_8(folder),
        Before::Numbered => {
            let mut other = host_at(&folder.with_extension("first"));
            drop(host);
            fill(&mut other, 1);
            other.save_workspace(folder, &[]).unwrap();
            assert_eq!(names(folder), ["stores-1", WORKSPACE_FILE]);
            fs::remove_dir_all(folder.with_extension("first")).unwrap();
        }
        Before::Nothing | Before::Plugins => {}
    }
}

/// Stops a save of workspace 2 over `before` at step `at`, and says whether it had that many.
fn stop_at(before: Before, at: usize, crash: bool) -> bool {
    let case = format!("{before:?}, step {at}, crash: {crash}");
    let folder = empty_folder(&format!("atomic-{before:?}"));
    let stores = empty_folder(&format!("atomic-{before:?}-stores"));
    make_old(before, &folder);
    let old = opened(&folder);
    let old_names = names(&folder);

    let mut host = host_at(&stores);
    fill(&mut host, 2);
    host.disk.fault.replace(Fault {
        at: Some(at),
        crash,
        ..Fault::default()
    });
    let saved = host.save_workspace(&folder, &[]);
    let log = host.disk.fault.take().log;
    let reached = at < log.len();
    let case = format!("{case}, {:?}", log.get(at));

    if crash {
        drop(host);
        let now = opened(&folder);
        assert!(now == old || now == Some(whole(2)), "{case}: {now:?}");
        if saved.is_ok() {
            assert_eq!(now, Some(whole(2)), "{case}: a save that returned stays");
        }
        host = host_at(&stores);
        assert!(host.graph_mut().add_window(WindowId(2)));
    } else if saved.is_err() {
        assert_eq!(opened(&folder), old, "{case}: a save that failed");
        assert_eq!(host.storage.borrow().folder(), stores, "{case}");
        assert_eq!(names(&folder), old_names, "{case}: nothing is left");
    }
    // The next save goes through and clears what the stopped one left.
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(opened(&folder), Some(whole(2)), "{case}: the next save");
    host.save_workspace(&folder, &[]).unwrap();
    let left = names(&folder);
    assert_eq!(left.len(), 2, "{case}: a file and its stores: {left:?}");
    drop(host);
    for folder in [&folder, &stores] {
        fs::remove_dir_all(folder).unwrap();
    }
    reached
}

fn stop_everywhere(before: Before) {
    for crash in [true, false] {
        let steps = (0..100)
            .take_while(|&at| stop_at(before, at, crash))
            .count();
        assert!((10..100).contains(&steps), "{before:?}: {steps} steps");
    }
}

#[test]
fn a_first_save_is_whole_or_absent() {
    stop_everywhere(Before::Nothing);
}

#[test]
fn a_save_over_an_older_version_is_all_or_nothing() {
    stop_everywhere(Before::Version8);
}

#[test]
fn a_save_never_fills_the_folder_an_older_file_would_read() {
    stop_everywhere(Before::Version8NoStores);
}

#[test]
fn a_save_over_a_workspace_is_all_or_nothing() {
    stop_everywhere(Before::Plugins);
}

#[test]
fn a_save_over_numbered_stores_is_all_or_nothing() {
    stop_everywhere(Before::Numbered);
}

#[test]
fn the_names_new_stores_need_are_on_disk_before_the_rename() {
    let folder = empty_folder("atomic-order");
    let stores = empty_folder("atomic-order-stores");
    make_old(Before::Plugins, &folder);
    let mut host = host_at(&stores);
    fill(&mut host, 2);
    host.disk.fault.take();
    host.save_workspace(&folder, &[]).unwrap();
    let own = folder.file_name().unwrap().to_str().unwrap();
    let sync_own = format!("sync {own}");
    assert_eq!(
        host.disk.fault.take().log,
        [
            "create stores-1",
            "create test.own2",
            "write store",
            "sync test.own2",
            "create test.shared",
            "write store",
            "sync test.shared",
            "sync stores-1",
            "write workspace.json.partial",
            &sync_own,
            "rename workspace.json",
            &sync_own,
            "remove store",
            "remove test.own1",
            "remove store",
            "remove test.shared",
            "remove write test.own1",
            "remove write test.shared",
            "remove in use",
            "remove plugins",
        ]
    );
    drop(host);
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(stores).unwrap();
}

#[test]
fn a_save_in_place_copies_no_store_and_syncs_those_that_changed() {
    let folder = empty_folder("atomic-in-place");
    let stores = empty_folder("atomic-in-place-stores");
    make_old(Before::Plugins, &folder);
    let mut host = host_at(&stores);
    fill(&mut host, 2);
    host.save_workspace(&folder, &[]).unwrap();
    host.disk.fault.take();
    let sync_own = format!("sync {}", folder.file_name().unwrap().display());
    set(&host, "test.shared", vec![3]);
    let in_place = [&sync_own, "rename workspace.json", &sync_own];
    host.save_workspace(&folder, &[]).unwrap();
    let first = host.disk.fault.take().log;
    assert_eq!(
        first[..4],
        [
            "sync test.own2",
            "sync test.shared",
            "sync stores-1",
            "write workspace.json.partial"
        ],
        "an open or a move doesn't know which names are on disk"
    );
    assert_eq!(first[4..], in_place);
    set(&host, "test.shared", vec![4]);
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(
        host.disk.fault.take().log[..3],
        [
            "sync test.shared",
            "sync stores-1",
            "write workspace.json.partial"
        ],
        "only the store that changed"
    );
    host.save_workspace(&folder, &[]).unwrap();
    let unchanged = host.disk.fault.take().log;
    assert_eq!(unchanged[0], "write workspace.json.partial");
    assert_eq!(unchanged[1..], in_place);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(stores).unwrap();
}

#[test]
fn an_older_workspace_moves_to_the_new_version_in_place() {
    let folder = empty_folder("atomic-upgrade");
    make_old(Before::Version8, &folder);
    let path = folder.join(WORKSPACE_FILE);
    let old = fs::read(&path).unwrap();
    let save = |at| {
        let mut host = host_at(&folder.with_extension("upgrade"));
        host.open_workspace(&folder).unwrap();
        assert_eq!(fs::read(&path).unwrap(), old, "an open changes nothing");
        host.disk.fault.replace(Fault {
            at,
            crash: true,
            ..Fault::default()
        });
        let saved = host.save_workspace(&folder, &[]).is_ok();
        (saved, host.disk.fault.take().log.len())
    };
    for at in 0.. {
        let (saved, steps) = save(Some(at));
        assert_eq!(opened(&folder), Some(whole(1)), "step {at}");
        if fs::read(&path).unwrap() != old {
            as_version_8(&folder);
        }
        if saved && at >= steps {
            break;
        }
    }
    save(None);
    let text = fs::read_to_string(&path).unwrap();
    let read = Workspace::from_json(&text).unwrap().workspace;
    assert_eq!(read.stores, StoresFolder::Plugins, "the stores stay");
    assert!(
        text.contains("\"version\": 10"),
        "so an older app refuses it"
    );
    assert_eq!(opened(&folder), Some(whole(1)));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn stores_in_use_stay_until_their_process_ends() {
    let folder = empty_folder("atomic-live");
    let stores = empty_folder("atomic-live-stores");
    make_old(Before::Plugins, &folder);
    let mut live = host_at(&folder.with_extension("live"));
    live.open_workspace(&folder).unwrap();

    let mut other = host_at(&stores);
    fill(&mut other, 2);
    other.save_workspace(&folder, &[]).unwrap();
    assert_eq!(opened(&folder), Some(whole(2)));
    assert_eq!(names(&folder), ["plugins", "stores-1", WORKSPACE_FILE]);
    assert_eq!(get(&live, "test.shared"), whole(1).shared, "first read now");

    // The process whose workspace was replaced saves its own again, whole.
    live.save_workspace(&folder, &[]).unwrap();
    assert_eq!(opened(&folder), Some(whole(1)));
    assert_eq!(names(&folder), ["plugins", "stores-1", WORKSPACE_FILE]);

    drop(live);
    other.save_workspace(&folder, &[]).unwrap();
    assert_eq!(opened(&folder), Some(whole(2)));
    assert_eq!(names(&folder), ["stores-1", WORKSPACE_FILE]);
    drop(other);
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(stores).unwrap();
}

#[test]
fn a_new_workspaces_stores_are_in_use_before_its_first_save() {
    let folder = empty_folder("atomic-unsaved");
    let stores = empty_folder("atomic-unsaved-stores");
    let mut unsaved = host_at(&folder.join(PLUGINS_FOLDER));
    fill(&mut unsaved, 1);
    let mut other = host_at(&stores);
    fill(&mut other, 2);
    other.save_workspace(&folder, &[]).unwrap();
    assert_eq!(opened(&folder), Some(whole(2)));
    unsaved.save_workspace(&folder, &[]).unwrap();
    assert_eq!(opened(&folder), Some(whole(1)));
    drop((unsaved, other));
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(stores).unwrap();
}

#[test]
fn stores_a_save_kept_unread_are_in_use() {
    let folder = empty_folder("atomic-unread");
    let stores = empty_folder("atomic-unread-stores");
    // What a crash before the first `workspace.json` leaves, which the next run takes over.
    fill(&mut host_at(&folder.join(PLUGINS_FOLDER)), 1);
    let mut live = host_at(&folder.join(PLUGINS_FOLDER));
    assert!(live.graph_mut().add_window(WindowId(1)));
    live.save_workspace(&folder, &[]).unwrap();
    let mut other = host_at(&stores);
    fill(&mut other, 2);
    other.save_workspace(&folder, &[]).unwrap();
    live.save_workspace(&folder, &[]).unwrap();
    assert_eq!(opened(&folder), Some(whole(1)));
    drop((live, other));
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(stores).unwrap();
}

#[test]
fn a_save_removes_only_what_it_wrote() {
    let folder = empty_folder("atomic-foreign");
    let stores = empty_folder("atomic-foreign-stores");
    make_old(Before::Plugins, &folder);
    let outside = empty_folder("atomic-foreign-outside");
    let linked = outside.join("test.a").join("store");
    let kept: Vec<PathBuf> = [
        "plugins/test.shared/notes.txt",
        "plugins/readme",
        "plugins/My Files/store",
        "plugins/test.theirs/store",
        "stores-7/photo",
        "stores-007/test.a/store",
        "stores-old/test.a/store",
        "journals/1",
    ]
    .iter()
    .map(|name| folder.join(name))
    .chain([linked.clone()])
    .collect();
    for path in &kept {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "theirs").unwrap();
    }
    // It has the bytes of a store, but is behind a link.
    fs::write(&linked, b"ACHS\x01").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, folder.join("stores-8")).unwrap();
    // What a crash can leave: a store cut short, a partial one and an empty folder.
    let left = folder.join("stores-6");
    for (plugin, file, bytes) in [
        ("test.a", "store", &b"AC"[..]),
        ("test.b", "store.partial.5e", b"ACHS\x01\x02"),
    ] {
        fs::create_dir_all(left.join(plugin)).unwrap();
        fs::write(left.join(plugin).join(file), bytes).unwrap();
    }
    fs::create_dir(left.join("test.c")).unwrap();

    let mut host = host_at(&stores);
    fill(&mut host, 2);
    host.save_workspace(&folder, &[]).unwrap();
    for path in &kept {
        assert!(path.is_file(), "{}", path.display());
    }
    assert!(!left.exists(), "the leftovers of a crash go");
    assert!(!folder.join("plugins/test.own1").exists(), "the old stores");
    assert!(!folder.join("plugins/test.shared/store").exists());
    assert!(!folder.join("plugins").join(IN_USE_FILE).exists());
    assert_eq!(opened(&folder), Some(whole(2)));
    drop(host);
    for folder in [folder, stores, outside] {
        fs::remove_dir_all(folder).unwrap();
    }
}

/// An empty file can be a store that a crash cut short, and a copy of a store has its bytes. So
/// only the name says whose a file in a plugin's folder is.
#[test]
fn a_save_keeps_files_of_other_names_beside_a_store() {
    let folder = empty_folder("atomic-other-names");
    let stores = empty_folder("atomic-other-names-stores");
    make_old(Before::Plugins, &folder);
    let plugin = folder.join(PLUGINS_FOLDER).join("test.own1");
    let bytes = fs::read(plugin.join("store")).unwrap();
    let theirs = [
        ("notes.txt", &b""[..]),
        ("store.bak", &bytes),
        ("store.part", b""),
        ("my store", &bytes),
    ];
    for (name, bytes) in theirs {
        fs::write(plugin.join(name), bytes).unwrap();
    }

    let mut host = host_at(&stores);
    fill(&mut host, 2);
    host.save_workspace(&folder, &[]).unwrap();
    assert!(!plugin.join("store").exists(), "the old store goes");
    for (name, bytes) in theirs {
        assert_eq!(fs::read(plugin.join(name)).unwrap(), bytes, "{name}");
    }
    assert_eq!(opened(&folder), Some(whole(2)));
    drop(host);
    for folder in [folder, stores] {
        fs::remove_dir_all(folder).unwrap();
    }
}

/// The bytes of a store aren't enough to delete a file: it has to be in a plugin's own folder.
#[test]
fn a_save_deletes_stores_only_in_folders_of_plugins() {
    let folder = empty_folder("atomic-plugin-folders");
    let stores = empty_folder("atomic-plugin-folders-stores");
    make_old(Before::Plugins, &folder);
    let plugins = folder.join(PLUGINS_FOLDER);
    // Someone's copy of a store, under a name that no plugin has, and an empty folder of theirs.
    let copy = plugins.join("My Copy");
    let empty = plugins.join("My Empty");
    for theirs in [&copy, &empty] {
        fs::create_dir(theirs).unwrap();
    }
    fs::copy(plugins.join("test.own1/store"), copy.join("store")).unwrap();
    // A plugin's name on something that isn't a folder in this one.
    let file = plugins.join("test.file");
    fs::write(&file, b"ACHS\x01").unwrap();
    let outside = empty_folder("atomic-plugin-folders-outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("store"), b"ACHS\x01").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, plugins.join("test.link")).unwrap();

    let mut host = host_at(&stores);
    fill(&mut host, 2);
    host.save_workspace(&folder, &[]).unwrap();
    assert!(!plugins.join("test.own1").exists(), "the old store goes");
    assert!(copy.join("store").is_file(), "a copy in another folder");
    assert!(empty.is_dir());
    assert!(file.is_file());
    assert!(outside.join("store").is_file(), "behind a link");
    drop(host);
    for folder in [folder, stores, outside] {
        fs::remove_dir_all(folder).unwrap();
    }
}

/// The save can't use what is there as a folder, so it copies what it had read to a new one and
/// leaves the file.
#[test]
fn a_file_in_the_place_of_the_stores_stays_and_the_save_makes_a_new_folder() {
    let folder = empty_folder("atomic-file");
    let mut host = host_that_read_one(&folder);
    let plugins = folder.join(PLUGINS_FOLDER);
    fs::remove_dir_all(&plugins).unwrap();
    fs::write(&plugins, b"not a folder").unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(names(&folder), ["plugins", "stores-1", WORKSPACE_FILE]);
    assert_eq!(fs::read(&plugins).unwrap(), b"not a folder");
    assert_eq!(opened(&folder).unwrap().shared, whole(1).shared);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

/// Without permission to look, the host can't tell whether the stores are there. Taking them for
/// gone would save the workspace without them.
#[cfg(unix)]
#[test]
fn stores_that_cannot_be_looked_at_are_not_taken_for_gone() {
    use std::os::unix::fs::PermissionsExt as _;

    let folder = empty_folder("atomic-no-permission");
    let to = empty_folder("atomic-no-permission-to");
    let mut host = host_that_read_one(&folder);
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    let refused = host.save_workspace(&to, &[]);
    let read = crate::storage::tests::value(&mut host.storage.borrow_mut(), "test.own1", "k");
    allow(0o755);
    let error = refused.unwrap_err();
    assert!(
        matches!(&error, WorkspaceError::Io { error, .. } if error.kind() == std::io::ErrorKind::PermissionDenied),
        "{error}"
    );
    assert!(!to.join(WORKSPACE_FILE).exists(), "nothing was saved");
    assert!(host.lost_stores().is_empty());
    assert!(!read.unwrap_err().message.ends_with("is gone"));

    host.save_workspace(&to, &[]).unwrap();
    assert!(host.lost_stores().is_empty());
    assert_eq!(opened(&to), Some(whole(1)), "with every store");
    drop(host);
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(to).unwrap();
}

#[test]
fn a_rename_that_reports_a_failure_but_was_made_keeps_its_stores() {
    let folder = empty_folder("atomic-lying");
    let stores = empty_folder("atomic-lying-stores");
    make_old(Before::Plugins, &folder);
    let mut host = host_at(&stores);
    fill(&mut host, 2);
    host.disk.fault.replace(Fault {
        // The rename, as in `the_names_new_stores_need_are_on_disk_before_the_rename`.
        at: Some(10),
        renames_anyway: true,
        ..Fault::default()
    });
    let error = host.save_workspace(&folder, &[]).unwrap_err();
    assert!(
        matches!(&error, WorkspaceError::Io { path, .. } if path.ends_with(WORKSPACE_FILE)),
        "{error}"
    );
    assert_eq!(opened(&folder), Some(whole(2)));
    drop(host);
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(stores).unwrap();
}

#[test]
fn a_new_workspace_that_stored_nothing_yet_never_meets_another_ones_stores() {
    let folder = empty_folder("atomic-meet");
    let stores = empty_folder("atomic-meet-stores");
    let mut unsaved = host_at(&folder.join(PLUGINS_FOLDER));
    assert_eq!(get(&unsaved, "test.shared"), None, "reads before it writes");
    let mut other = host_at(&stores);
    fill(&mut other, 2);
    other.save_workspace(&folder, &[]).unwrap();
    drop(other);
    fill(&mut unsaved, 1);
    assert_eq!(opened(&folder), Some(whole(2)), "its stores are its own");
    unsaved.save_workspace(&folder, &[]).unwrap();
    assert_eq!(opened(&folder), Some(whole(1)));
    drop(unsaved);
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(stores).unwrap();
}

#[test]
fn stores_a_new_workspace_only_read_are_in_use() {
    let folder = empty_folder("atomic-read");
    let stores = empty_folder("atomic-read-stores");
    fill(&mut host_at(&folder.join(PLUGINS_FOLDER)), 1);
    let reader = host_at(&folder.join(PLUGINS_FOLDER));
    assert_eq!(get(&reader, "test.shared"), whole(1).shared);
    let mut other = host_at(&stores);
    fill(&mut other, 2);
    other.save_workspace(&folder, &[]).unwrap();
    assert_eq!(get(&reader, "test.own1"), whole(1).own, "read only now");
    drop((reader, other));
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(stores).unwrap();
}

/// A host that opened workspace 1 in `folder` and read only `test.shared`.
fn host_that_read_one(folder: &Path) -> Host {
    make_old(Before::Plugins, folder);
    let mut host = host_at(&folder.with_extension("live"));
    host.open_workspace(folder).unwrap();
    assert_eq!(get(&host, "test.shared"), whole(1).shared);
    host
}

/// Deletes the stores under [`host_that_read_one`], as another process may where nothing can be
/// locked.
fn host_with_deleted_stores(folder: &Path, keep_folder: bool) -> Host {
    let host = host_that_read_one(folder);
    let stores = folder.join(PLUGINS_FOLDER);
    fs::remove_dir_all(&stores).unwrap();
    if keep_folder {
        fs::create_dir(&stores).unwrap();
        fs::write(stores.join(".DS_Store"), b"").unwrap();
    }
    host
}

#[test]
fn a_save_restores_deleted_stores_it_read_and_reports_the_others() {
    for (elsewhere, keep_folder) in [(true, true), (true, false), (false, true), (false, false)] {
        let case = format!("elsewhere: {elsewhere}, folder kept: {keep_folder}");
        let folder = empty_folder("atomic-deleted");
        let mut host = host_with_deleted_stores(&folder, keep_folder);
        let to = if elsewhere {
            empty_folder("atomic-deleted-to")
        } else {
            folder.clone()
        };
        host.save_workspace(&to, &[]).unwrap();
        assert_eq!(host.lost_stores(), ["test.own1"], "{case}");
        let found = opened(&to).unwrap();
        assert_eq!(found.shared, whole(1).shared, "{case}: it was in memory");
        assert_eq!(found.own, None, "{case}");
        host.save_workspace(&to, &[]).unwrap();
        assert!(host.lost_stores().is_empty(), "{case}: reported once");
        assert_eq!(opened(&to), Some(found), "{case}");
        drop(host);
        for folder in BTreeSet::from([folder, to]) {
            fs::remove_dir_all(folder).unwrap();
        }
    }
}

#[test]
fn a_loss_is_reported_whatever_the_host_does_before_it_saves() {
    let to = empty_folder("atomic-loss-to");
    let refused = |host: &Host| {
        let mut storage = host.storage.borrow_mut();
        let read = crate::storage::tests::value(&mut storage, "test.own1", "k");
        // An empty answer would let the plugin write over the store if it comes back.
        assert!(read.unwrap_err().message.ends_with("is gone"));
        assert!(storage.set("test.own1", "k".into(), vec![1]).is_err());
        // One it read answers from memory, and can't be written until a save settles it.
        assert!(crate::storage::tests::value(&mut storage, "test.shared", "k").is_ok());
        assert!(storage.set("test.shared", "k".into(), vec![1]).is_err());
    };
    for step in ["use it", "fail to save", "fail to open"] {
        let folder = empty_folder("atomic-loss");
        let mut host = host_with_deleted_stores(&folder, false);
        match step {
            "use it" => refused(&host),
            "fail to save" => {
                host.disk.fault.borrow_mut().at = Some(4);
                assert!(host.save_workspace(&to, &[]).is_err());
                host.disk.fault.take();
                refused(&host);
            }
            _ => {
                let bad = empty_folder("atomic-loss-bad");
                make_old(Before::Nothing, &bad);
                let nodes = [1, 0].map(|index| achart_core::SavedNode {
                    id: achart_core::NodeId::from_index(index),
                    description: achart_core::NodeDescription {
                        kind: "test.none".into(),
                        settings: Vec::new(),
                        settings_version: 1,
                    },
                });
                let out_of_order = Workspace {
                    graph: achart_core::SavedGraph {
                        nodes: nodes.into(),
                        ..Default::default()
                    },
                    windows: Vec::new(),
                    shells: std::collections::BTreeMap::new(),
                    stores: StoresFolder::Plugins,
                };
                fs::write(bad.join(WORKSPACE_FILE), out_of_order.to_json()).unwrap();
                // It fails after the host switched to the other stores.
                let error = host.open_workspace(&bad).unwrap_err();
                assert!(matches!(error, WorkspaceError::Load(_)), "{error}");
                fs::remove_dir_all(bad).unwrap();
            }
        }
        host.save_workspace(&to, &[]).unwrap();
        assert_eq!(host.lost_stores(), ["test.own1"], "{step}");
        assert_eq!(opened(&to).unwrap().shared, whole(1).shared, "{step}");
        assert_eq!(get(&host, "test.own1"), None, "{step}: given up");
        set(&host, "test.own1", vec![1]);
        drop(host);
        fs::remove_dir_all(folder).unwrap();
        fs::remove_dir_all(&to).unwrap();
    }
}

#[test]
fn a_loss_before_any_read_is_reported() {
    let folder = empty_folder("atomic-unread-loss");
    make_old(Before::Plugins, &folder);
    let mut host = host_at(&folder.with_extension("live"));
    host.open_workspace(&folder).unwrap();
    fs::remove_dir_all(folder.join(PLUGINS_FOLDER)).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(host.lost_stores(), ["test.own1", "test.shared"]);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_store_written_or_moved_survives_the_loss_of_its_folder() {
    let stores = empty_folder("atomic-written");
    let folder = empty_folder("atomic-written-to");
    let mut host = host_at(&stores);
    fill(&mut host, 1);
    fs::remove_dir_all(&stores).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(opened(&folder), Some(whole(1)), "after a write");
    let moved = host.storage.borrow().folder().to_path_buf();
    fs::remove_dir_all(moved).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(opened(&folder), Some(whole(1)), "after a move");
    assert!(host.lost_stores().is_empty());
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_store_that_cannot_be_read_fails_the_save() {
    let folder = empty_folder("atomic-unreadable");
    let to = empty_folder("atomic-unreadable-to");
    let mut host = host_that_read_one(&folder);
    let store = folder.join("plugins/test.own1/store");
    fs::remove_file(&store).unwrap();
    fs::create_dir(&store).unwrap();
    let error = host.save_workspace(&to, &[]).unwrap_err();
    assert!(
        matches!(&error, WorkspaceError::Io { path, .. } if *path == store),
        "{error}"
    );
    assert!(host.lost_stores().is_empty(), "it is there");

    // In place the graph is saved all the same, and the stores there stay.
    fs::remove_file(folder.join("plugins/test.shared/store")).unwrap();
    for _ in 0..2 {
        host.save_workspace(&folder, &[]).unwrap();
        assert_eq!(host.lost_stores(), ["test.shared"], "until it is copied");
        assert_eq!(names(&folder), ["plugins", WORKSPACE_FILE]);
    }
    fs::remove_dir(&store).unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert_eq!(host.lost_stores(), ["test.own1"]);
    assert_eq!(opened(&folder).unwrap().shared, whole(1).shared);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(to).unwrap();
}

#[test]
fn a_lock_file_that_someone_deletes_costs_no_store() {
    let folder = empty_folder("atomic-no-lock-file");
    let stores = empty_folder("atomic-no-lock-file-stores");
    let mut live = host_that_read_one(&folder);
    fs::remove_file(folder.join(PLUGINS_FOLDER).join(IN_USE_FILE)).unwrap();
    live.save_workspace(&folder, &[]).unwrap();
    assert!(live.lost_stores().is_empty());
    assert_eq!(opened(&folder), Some(whole(1)));
    let mut other = host_at(&stores);
    fill(&mut other, 2);
    other.save_workspace(&folder, &[]).unwrap();
    assert_eq!(get(&live, "test.own1"), whole(1).own, "locked again");
    drop((live, other));
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(stores).unwrap();
}

/// Windows moves no folder that holds an open file.
#[cfg(unix)]
#[test]
fn a_folder_put_in_the_place_of_a_live_ones_keeps_its_stores() {
    let folder = empty_folder("atomic-replaced");
    let aside = empty_folder("atomic-replaced-aside");
    let stores = empty_folder("atomic-replaced-stores");
    make_old(Before::Numbered, &folder);
    let mut live = host_at(&folder.with_extension("live"));
    live.open_workspace(&folder).unwrap();
    assert_eq!(get(&live, "test.shared"), whole(1).shared);
    // As an app does with a workspace whose file is damaged.
    fs::rename(&folder, &aside).unwrap();
    let mut other = host_at(&stores);
    fill(&mut other, 2);
    other.save_workspace(&folder, &[]).unwrap();
    assert_eq!(
        names(&folder),
        ["stores-1", WORKSPACE_FILE],
        "the same name"
    );
    let mut storage = live.storage.borrow_mut();
    let write = storage.set("test.shared", "k".into(), vec![9]);
    assert!(write.is_err(), "not in the other's stores");
    let read = crate::storage::tests::value(&mut storage, "test.own1", "k");
    assert!(read.is_err(), "nor from them");
    drop(storage);

    live.save_workspace(&folder, &[]).unwrap();
    assert_eq!(live.lost_stores(), ["test.own1"], "it is in the one aside");
    let found = opened(&folder).unwrap();
    assert_eq!((found.window, found.shared), (1, whole(1).shared));
    other.save_workspace(&folder, &[]).unwrap();
    assert_eq!(
        opened(&folder),
        Some(whole(2)),
        "nobody wrote in its stores"
    );
    drop((live, other));
    for folder in [folder, aside, stores] {
        fs::remove_dir_all(folder).unwrap();
    }
}

/// As after a disk was mounted again or a backup put back while the app ran.
#[cfg(unix)]
#[test]
fn a_folder_that_came_back_as_another_keeps_the_stores_nobody_read() {
    let folder = empty_folder("atomic-came-back");
    let mut host = host_that_read_one(&folder);
    let stores = folder.join(PLUGINS_FOLDER);
    let unread = stores.join("test.own1").join("store");
    let bytes = fs::read(&unread).unwrap();
    fs::remove_dir_all(&stores).unwrap();
    fs::create_dir_all(unread.parent().unwrap()).unwrap();
    fs::write(&unread, &bytes).unwrap();
    for lost in [vec!["test.own1"], Vec::new()] {
        host.save_workspace(&folder, &[]).unwrap();
        assert_eq!(host.lost_stores(), lost);
        assert_eq!(fs::read(&unread).unwrap(), bytes, "left to be found");
    }
    assert_eq!(opened(&folder).unwrap().shared, whole(1).shared);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_cleared_store_is_not_lost() {
    use achart_host::StorageBackend as _;

    let folder = empty_folder("atomic-cleared");
    make_old(Before::Plugins, &folder);
    let mut host = host_at(&folder.with_extension("live"));
    host.open_workspace(&folder).unwrap();
    host.storage.borrow_mut().clear("test.own1").unwrap();
    host.save_workspace(&folder, &[]).unwrap();
    assert!(host.lost_stores().is_empty());
    assert_eq!(opened(&folder).unwrap().own, None);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn old_stores_stay_until_the_rename_is_on_disk_and_the_folder_is_locked() {
    for blocked in ["sync", "lock"] {
        let folder = empty_folder("atomic-keeps-old");
        let stores = empty_folder("atomic-keeps-old-stores");
        make_old(Before::Plugins, &folder);
        let mut host = host_at(&stores);
        fill(&mut host, 2);
        if blocked == "sync" {
            // The sync after the rename.
            host.disk.fault.borrow_mut().at = Some(11);
        } else {
            fs::remove_file(folder.join(LOCK_FILE)).unwrap();
            fs::create_dir(folder.join(LOCK_FILE)).unwrap();
        }
        host.save_workspace(&folder, &[]).unwrap();
        assert_eq!(opened(&folder), Some(whole(2)), "{blocked}");
        assert!(
            folder.join("plugins/test.own1/store").is_file(),
            "{blocked}"
        );
        drop(host);
        fs::remove_dir_all(folder).unwrap();
        fs::remove_dir_all(stores).unwrap();
    }
}

#[test]
fn a_named_stores_folder_that_is_gone_is_reported() {
    let folder = empty_folder("atomic-missing");
    make_old(Before::Numbered, &folder);
    fs::remove_dir_all(folder.join("stores-1")).unwrap();
    let mut host = host_at(&folder.with_extension("missing"));
    let opened = host.open_workspace(&folder).unwrap();
    assert_eq!(opened.missing_stores, Some(folder.join("stores-1")));
    assert_eq!(get(&host, "test.shared"), None);
    drop(host);

    // Without a store yet, `plugins` is missing and nothing is wrong.
    fs::remove_dir_all(&folder).unwrap();
    make_old(Before::Version8NoStores, &folder);
    let mut host = host_at(&folder.with_extension("missing"));
    assert_eq!(host.open_workspace(&folder).unwrap().missing_stores, None);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn an_open_that_fails_touches_nothing_and_keeps_the_stores() {
    let folder = empty_folder("atomic-newer");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(WORKSPACE_FILE), r#"{"version": 99}"#).unwrap();
    let stores = empty_folder("atomic-newer-stores");
    let mut host = host_at(&stores);
    set(&host, "test.shared", vec![5]);
    assert!(host.open_workspace(&folder).is_err());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "no lock file");
    assert_eq!(get(&host, "test.shared"), Some(vec![5]));
    drop(host);
    fs::remove_dir_all(folder).unwrap();
    fs::remove_dir_all(stores).unwrap();
}
