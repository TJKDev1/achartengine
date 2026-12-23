//! These run on a keychain file of their own, made by the system's `security` tool, which also
//! stands in for another program.

use std::ffi::{CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{fs, ptr};

use security_framework::os::macos::keychain::SecKeychain;

use super::{
    Added, DIALOGS, DialogsOff, Found, Item, Items as _, Keychain, KeychainError, KeychainPointer,
    turn_dialogs_off,
};
use crate::tests::empty_folder;

const SERVICE: &str = "achart.test";
const ACCOUNT: &str = "key";
const PASSWORD: &str = "test";

/// Runs `security` with `folder` as its home folder, so it leaves the user's list of keychains
/// alone.
fn security(folder: &Path, args: &[&str]) {
    let ran = Command::new("/usr/bin/security")
        .env("HOME", folder)
        .args(args)
        .output()
        .unwrap();
    assert!(ran.status.success(), "security {args:?}: {ran:?}");
}

/// Adds the test's item to the keychain `file` as another program does. `options` say who may
/// read it: by default only `security`.
fn add_as_another_program(folder: &Path, file: &str, secret: &str, options: &[&str]) {
    let item = ["add-generic-password", "-s", SERVICE, "-a", ACCOUNT, "-w"];
    security(folder, &[&item[..], &[secret], options, &[file]].concat());
}

/// Makes a keychain in a new folder named `name`, and returns both paths.
fn keychain_file(name: &str) -> (PathBuf, String) {
    let folder = empty_folder(name);
    fs::create_dir_all(folder.join("Library/Preferences")).unwrap();
    let file = folder.join("test.keychain").to_str().unwrap().to_owned();
    security(&folder, &["create-keychain", "-p", PASSWORD, &file]);
    security(&folder, &["unlock-keychain", "-p", PASSWORD, &file]);
    (folder, file)
}

/// A pointer to the keychain `file`, which stays valid for the rest of the test process.
#[expect(
    unsafe_code,
    reason = "the crate doesn't give a keychain's pointer, so the test opens it itself"
)]
fn pointer(file: &str) -> KeychainPointer {
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecKeychainOpen(path: *const c_char, keychain: *mut *const c_void) -> i32;
    }
    let path = CString::new(file).unwrap();
    let mut keychain = ptr::null();
    // SAFETY: `path` is a C string and `keychain` a live local that the call writes one pointer
    // into. Nothing releases it.
    let code = unsafe { SecKeychainOpen(path.as_ptr(), &raw mut keychain) };
    assert_eq!(code, 0);
    keychain
}

fn open(file: &str) -> Result<Keychain, KeychainError> {
    Keychain::open(SecKeychain::open(file)?, pointer(file), DialogsOff::new()?)
}

/// The test's item, which this program may read, and its secret.
fn readable(keychain: &Keychain) -> (Item, Vec<u8>) {
    match keychain.find(SERVICE, ACCOUNT).unwrap() {
        Found::Readable(item, secret) => (item, secret),
        Found::Nothing => panic!("there is no item"),
        Found::Refused(_) => panic!("the item is refused"),
    }
}

fn is_missing(keychain: &Keychain, service: &str) -> bool {
    matches!(keychain.find(service, ACCOUNT).unwrap(), Found::Nothing)
}

#[test]
fn an_item_is_added_once_read_and_deleted() {
    let (folder, file) = keychain_file("keychain-item");
    let keychain = open(&file).unwrap();

    assert!(is_missing(&keychain, SERVICE));
    let added = keychain.add(SERVICE, ACCOUNT, b"first").unwrap();
    assert_eq!(added, Added::Yes);
    let added = keychain.add(SERVICE, ACCOUNT, b"second").unwrap();
    assert_eq!(added, Added::AlreadyThere);
    let (item, secret) = readable(&keychain);
    assert_eq!(secret, b"first");
    assert!(is_missing(&keychain, "achart.other"));

    keychain.delete(item);
    assert!(is_missing(&keychain, SERVICE));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn deleting_an_item_that_another_process_replaced_leaves_the_new_one() {
    let (folder, file) = keychain_file("keychain-replaced");
    let keychain = open(&file).unwrap();
    keychain.add(SERVICE, ACCOUNT, b"old").unwrap();
    let (old, _) = readable(&keychain);

    let delete = ["delete-generic-password", "-s", SERVICE, "-a", ACCOUNT];
    security(&folder, &[&delete[..], &[&file]].concat());
    // `-A` lets every program read it, this test included.
    add_as_another_program(&folder, &file, "new", &["-A"]);
    keychain.delete(old);

    assert_eq!(readable(&keychain).1, b"new");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn another_programs_item_is_refused_and_can_be_replaced() {
    let (folder, file) = keychain_file("keychain-refused");
    add_as_another_program(&folder, &file, "theirs", &[]);
    let keychain = open(&file).unwrap();

    let Found::Refused(item) = keychain.find(SERVICE, ACCOUNT).unwrap() else {
        panic!("another program's item was readable or missing");
    };
    keychain.delete(item);
    let added = keychain.add(SERVICE, ACCOUNT, b"ours").unwrap();
    assert_eq!(added, Added::Yes);
    assert_eq!(readable(&keychain).1, b"ours");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_locked_keychain_is_known_as_locked() {
    let (folder, file) = keychain_file("keychain-locked");
    let keychain = open(&file).unwrap();
    keychain.add(SERVICE, ACCOUNT, b"key").unwrap();
    security(&folder, &["lock-keychain", &file]);

    // It was locked after it was opened.
    let found = keychain.find(SERVICE, ACCOUNT).map(|_| ());
    assert_eq!(found, Err(KeychainError::Locked));
    let added = keychain.add("achart.other", ACCOUNT, b"key");
    assert_eq!(added, Err(KeychainError::Locked));
    drop(keychain);
    let opened = open(&file).map(|_| ());
    assert_eq!(opened, Err(KeychainError::Locked));

    security(&folder, &["unlock-keychain", "-p", PASSWORD, &file]);
    assert_eq!(readable(&open(&file).unwrap()).1, b"key", "it was kept");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn dialogs_are_off_only_while_a_keychain_is_open() {
    let (folder, file) = keychain_file("keychain-dialogs");
    let keychain = open(&file).unwrap();
    assert!(!SecKeychain::user_interaction_allowed().unwrap());
    drop(keychain);

    // Other tests open keychains at the same time, so the rest runs with the lock held.
    let _one_at_a_time = DIALOGS.lock().unwrap();
    assert!(SecKeychain::user_interaction_allowed().unwrap());
    let app = turn_dialogs_off().unwrap();
    assert!(app.is_some());
    drop(turn_dialogs_off().unwrap());
    assert!(
        !SecKeychain::user_interaction_allowed().unwrap(),
        "an app that turned them off itself keeps them off"
    );
    drop(app);
    assert!(SecKeychain::user_interaction_allowed().unwrap());
    fs::remove_dir_all(folder).unwrap();
}
