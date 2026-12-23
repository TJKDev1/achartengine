//! These run on a keychain file of their own, made by the system's `security` tool, which also
//! stands in for another program.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use security_framework::os::macos::keychain::SecKeychain;

use super::{DIALOGS, DialogsOff, Keychain, KeychainError, Secret, turn_dialogs_off};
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

/// Makes a keychain in a new folder named `name`, and returns both paths.
fn keychain_file(name: &str) -> (PathBuf, String) {
    let folder = empty_folder(name);
    fs::create_dir_all(folder.join("Library/Preferences")).unwrap();
    let file = folder.join("test.keychain").to_str().unwrap().to_owned();
    security(&folder, &["create-keychain", "-p", PASSWORD, &file]);
    security(&folder, &["unlock-keychain", "-p", PASSWORD, &file]);
    (folder, file)
}

fn open(file: &str) -> Result<Keychain, KeychainError> {
    Keychain::open(SecKeychain::open(file)?, DialogsOff::new()?)
}

/// The secret [`Keychain::look_up`] reads, or `None` if it is refused.
fn read(keychain: &Keychain) -> Option<Vec<u8>> {
    match keychain.look_up(SERVICE, ACCOUNT).unwrap().unwrap().1 {
        Secret::Readable(secret) => Some(secret),
        Secret::Refused => None,
    }
}

#[test]
fn an_item_is_added_once_read_and_deleted() {
    let (folder, file) = keychain_file("keychain-item");
    let keychain = open(&file).unwrap();

    assert!(keychain.look_up(SERVICE, ACCOUNT).unwrap().is_none());
    assert!(keychain.add_item(SERVICE, ACCOUNT, b"first").unwrap());
    assert!(!keychain.add_item(SERVICE, ACCOUNT, b"second").unwrap());
    assert_eq!(read(&keychain).unwrap(), b"first");
    assert!(keychain.look_up("achart.other", ACCOUNT).unwrap().is_none());

    let (item, _) = keychain.look_up(SERVICE, ACCOUNT).unwrap().unwrap();
    item.delete();
    assert!(keychain.look_up(SERVICE, ACCOUNT).unwrap().is_none());
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn deleting_an_item_that_was_replaced_leaves_the_new_one() {
    let (folder, file) = keychain_file("keychain-replaced");
    let keychain = open(&file).unwrap();
    keychain.add_item(SERVICE, ACCOUNT, b"old").unwrap();
    let (first, _) = keychain.look_up(SERVICE, ACCOUNT).unwrap().unwrap();
    let (second, _) = keychain.look_up(SERVICE, ACCOUNT).unwrap().unwrap();

    first.delete();
    keychain.add_item(SERVICE, ACCOUNT, b"new").unwrap();
    second.delete();

    assert_eq!(read(&keychain).unwrap(), b"new");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn another_programs_item_is_refused_and_can_be_replaced() {
    let (folder, file) = keychain_file("keychain-refused");
    let add = ["add-generic-password", "-s", SERVICE, "-a", ACCOUNT];
    security(&folder, &[&add[..], &["-w", "theirs", &file]].concat());
    let keychain = open(&file).unwrap();

    let (item, secret) = keychain.look_up(SERVICE, ACCOUNT).unwrap().unwrap();
    assert!(matches!(secret, Secret::Refused));
    item.delete();
    assert!(keychain.add_item(SERVICE, ACCOUNT, b"ours").unwrap());
    assert_eq!(read(&keychain).unwrap(), b"ours");
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_locked_keychain_is_known_as_locked() {
    let (folder, file) = keychain_file("keychain-locked");
    let keychain = open(&file).unwrap();
    security(&folder, &["lock-keychain", &file]);

    let added = keychain.add_item(SERVICE, ACCOUNT, b"key");
    assert!(matches!(added, Err(KeychainError::Locked)), "{added:?}");
    drop(keychain);
    let opened = open(&file).map(|_| ());
    assert!(matches!(opened, Err(KeychainError::Locked)), "{opened:?}");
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
