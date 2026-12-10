use std::fs;

use achart_abi::ErrorKind;

use crate::tests::empty_folder;

use super::{FileStorage, STORE_FILE, Store, decode, encode};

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
