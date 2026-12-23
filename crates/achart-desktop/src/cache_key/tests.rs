use std::cell::{Cell, RefCell};
use std::error::Error as _;
use std::path::PathBuf;
use std::{fs, io, thread};

use super::in_keychain::ACCOUNT;
use super::{CacheKeyError, ModuleCacheKey, in_file, in_keychain};
use crate::keychain::{Added, Found, Items, KeychainError};
use crate::tests::empty_folder;

const SERVICE: &str = "achart.test";

/// An item of a [`FakeKeychain`]. The number tells it from one that takes its place.
#[derive(Clone)]
struct FakeItem {
    number: u32,
    secret: Vec<u8>,
    refused: bool,
}

/// A keychain in memory with room for the one item of `SERVICE` and `ACCOUNT`.
#[derive(Default)]
struct FakeKeychain {
    item: RefCell<Option<FakeItem>>,
    items_made: Cell<u32>,
    /// The key another process stores right after this one's next look.
    other_process: RefCell<Option<[u8; 32]>>,
    /// Whether deleting an item does nothing, as when the system refuses it.
    ignores_deletes: bool,
}

impl FakeKeychain {
    /// One whose item this app may read.
    fn readable(secret: &[u8]) -> Self {
        let keychain = Self::default();
        keychain.put(secret);
        keychain
    }

    /// One whose item another program made.
    fn refused(secret: &[u8]) -> Self {
        let keychain = Self::readable(secret);
        keychain.item.borrow_mut().as_mut().unwrap().refused = true;
        keychain
    }

    fn put(&self, secret: &[u8]) {
        self.items_made.set(self.items_made.get() + 1);
        *self.item.borrow_mut() = Some(FakeItem {
            number: self.items_made.get(),
            secret: secret.to_vec(),
            refused: false,
        });
    }

    fn secret(&self) -> Vec<u8> {
        self.item.borrow().as_ref().unwrap().secret.clone()
    }
}

impl Items for FakeKeychain {
    type Item = u32;

    fn find(&self, service: &str, account: &str) -> Result<Found<u32>, KeychainError> {
        assert_eq!((service, account), (SERVICE, ACCOUNT));
        let found = match self.item.borrow().clone() {
            None => Found::Nothing,
            Some(item) if item.refused => Found::Refused(item.number),
            Some(item) => Found::Readable(item.number, item.secret),
        };
        if let Some(key) = self.other_process.take() {
            self.put(&key);
        }
        Ok(found)
    }

    fn add(&self, service: &str, account: &str, secret: &[u8]) -> Result<Added, KeychainError> {
        assert_eq!((service, account), (SERVICE, ACCOUNT));
        if self.item.borrow().is_some() {
            return Ok(Added::AlreadyThere);
        }
        self.put(secret);
        Ok(Added::Yes)
    }

    fn delete(&self, item: u32) {
        if !self.ignores_deletes {
            self.item.borrow_mut().take_if(|held| held.number == item);
        }
    }
}

#[test]
fn the_keychain_gets_a_random_key_once() {
    let keychain = FakeKeychain::default();
    let key = in_keychain::key(&keychain, SERVICE).unwrap();
    assert_eq!(keychain.secret(), key.bytes());
    assert_eq!(in_keychain::key(&keychain, SERVICE).unwrap(), key);
    assert_eq!(keychain.items_made.get(), 1);

    let other = in_keychain::key(&FakeKeychain::default(), SERVICE).unwrap();
    assert_ne!(other, key, "each key is random");
}

#[test]
fn an_item_without_a_key_for_this_app_is_replaced() {
    for (case, keychain) in [
        ("too short", FakeKeychain::readable(&[1; 31])),
        ("too long", FakeKeychain::readable(&[1; 33])),
        ("only zeros", FakeKeychain::readable(&[0; 32])),
        ("another build's", FakeKeychain::refused(&[1; 32])),
    ] {
        let key = in_keychain::key(&keychain, SERVICE).unwrap();
        assert_eq!(keychain.secret(), key.bytes(), "{case}");
        assert_ne!(key.bytes(), &[1; 32], "{case}");
        assert_eq!(keychain.items_made.get(), 2, "{case}");
    }
}

#[test]
fn a_key_another_process_stores_meanwhile_is_used() {
    for (case, keychain) in [
        ("first start", FakeKeychain::default()),
        ("wrong length", FakeKeychain::readable(&[1; 5])),
        ("refused", FakeKeychain::refused(&[1; 32])),
    ] {
        *keychain.other_process.borrow_mut() = Some([9; 32]);
        let key = in_keychain::key(&keychain, SERVICE).unwrap();
        assert_eq!(key.bytes(), &[9; 32], "{case}");
        assert_eq!(keychain.secret(), [9; 32], "{case}");
    }
}

#[test]
fn an_item_that_cannot_be_replaced_is_an_error() {
    let mut keychain = FakeKeychain::refused(&[1; 32]);
    keychain.ignores_deletes = true;
    let refused = in_keychain::key(&keychain, SERVICE);
    assert!(
        matches!(refused, Err(CacheKeyError::NotReplaced)),
        "{refused:?}"
    );
}

#[test]
fn a_file_gets_a_random_key_once() {
    let folder = empty_folder("cache-key-file");
    let path = folder.join("new").join("modules.key");
    let key = in_file::key(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), key.bytes());
    assert_eq!(in_file::key(&path).unwrap(), key);
    assert_ne!(in_file::key(&folder.join("other.key")).unwrap(), key);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_keychain_that_fails_gives_its_error() {
    let locked = CacheKeyError::from(KeychainError::Locked);
    assert!(matches!(locked, CacheKeyError::KeychainLocked));
    let failed = CacheKeyError::from(KeychainError::Failed("why".into()));
    assert!(matches!(failed, CacheKeyError::Keychain(why) if why == "why"));
}

#[test]
fn a_file_without_a_key_gets_one() {
    let folder = empty_folder("cache-key-no-key");
    let path = folder.join("modules.key");
    in_file::key(&path).unwrap();
    for (case, stored) in [
        ("empty", vec![]),
        ("too short", vec![1; 31]),
        ("too long", vec![1; 33]),
        ("only zeros", vec![0; 32]),
    ] {
        fs::write(&path, &stored).unwrap();
        let key = in_file::key(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), key.bytes(), "{case}");
        assert_ne!(key.bytes().as_slice(), stored, "{case}");
        assert_eq!(in_file::key(&path).unwrap(), key, "{case}: it stays");
    }
    fs::remove_dir_all(folder).unwrap();
}

#[cfg(not(target_os = "macos"))]
#[test]
fn the_apps_key_is_in_the_file() {
    let folder = empty_folder("cache-key-app");
    let path = folder.join("modules.key");
    let key = super::module_cache_key(SERVICE, &path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), key.bytes());
    fs::remove_dir_all(folder).unwrap();
}

#[cfg(unix)]
mod unix {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

    use super::super::in_file::unix::{check_owned_file, is_at};
    use super::{empty_folder, fs, in_file, io};

    #[test]
    fn a_file_others_could_read_is_replaced_by_a_private_one() {
        let folder = empty_folder("cache-key-private");
        let path = folder.join("modules.key");
        let mode = || fs::metadata(&path).unwrap().mode() & 0o777;
        in_file::key(&path).unwrap();
        assert_eq!(mode(), 0o600, "a new file");
        for open_to in [0o640, 0o604] {
            fs::write(&path, [1; 32]).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(open_to)).unwrap();
            let opened_before = fs::File::open(&path).unwrap();

            let key = in_file::key(&path).unwrap();

            assert_ne!(key.bytes(), &[1; 32], "{open_to:o}");
            assert_eq!(fs::read(&path).unwrap(), key.bytes(), "{open_to:o}");
            assert_eq!(mode(), 0o600, "{open_to:o}");
            let old = io::read_to_string(opened_before).unwrap();
            assert_eq!(old.as_bytes(), [1; 32], "{open_to:o}: no new key in it");
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_link_is_refused_and_its_target_left_alone() {
        let folder = empty_folder("cache-key-link");
        fs::create_dir_all(&folder).unwrap();
        let (target, path) = (folder.join("target"), folder.join("modules.key"));
        fs::write(&target, b"mine").unwrap();
        symlink(&target, &path).unwrap();

        let refused = in_file::key(&path).unwrap_err().to_string();

        assert!(refused.ends_with("it isn't a regular file"), "{refused}");
        assert_eq!(fs::read(&target).unwrap(), b"mine");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_replaced_since_it_was_opened_is_noticed() {
        let folder = empty_folder("cache-key-replaced");
        let path = folder.join("modules.key");
        in_file::key(&path).unwrap();
        let opened = fs::File::open(&path).unwrap();
        let metadata = opened.metadata().unwrap();
        assert!(is_at(&path, &metadata));
        fs::remove_file(&path).unwrap();
        assert!(!is_at(&path, &metadata), "it is gone");
        in_file::key(&path).unwrap();
        assert!(!is_at(&path, &metadata), "another file is there");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_of_another_user_is_refused_by_name() {
        let folder = empty_folder("cache-key-owner");
        let path = folder.join("modules.key");
        in_file::key(&path).unwrap();
        let metadata = fs::metadata(&path).unwrap();
        let owner = metadata.uid();
        assert!(check_owned_file(&metadata, owner).is_ok());
        let refused = check_owned_file(&metadata, owner.wrapping_add(1)).unwrap_err();
        assert_eq!(
            refused.to_string(),
            format!("it belongs to another user (id {owner})")
        );
        fs::remove_dir_all(folder).unwrap();
    }
}

#[test]
fn starts_at_the_same_time_get_one_key_from_a_file() {
    let folder = empty_folder("cache-key-race");
    let path = folder.join("modules.key");
    let keys: Vec<ModuleCacheKey> = thread::scope(|scope| {
        let starts: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| in_file::key(&path).unwrap()))
            .collect();
        starts
            .into_iter()
            .map(|start| start.join().unwrap())
            .collect()
    });
    assert!(keys.iter().all(|key| *key == keys[0]));
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_lock_that_another_holds_is_given_up_on() {
    let folder = empty_folder("cache-key-held");
    let path = folder.join("modules.key");
    in_file::key(&path).unwrap();
    // Two opens of one file lock each other out as two processes do.
    let holder = fs::File::open(&path).unwrap();
    holder.lock().unwrap();
    let file = fs::File::open(&path).unwrap();

    let held = in_file::lock(&file, 3).unwrap_err();
    assert_eq!(held.kind(), io::ErrorKind::WouldBlock);

    // One that is let go within the wait is taken.
    thread::scope(|scope| {
        let waiting = scope.spawn(|| in_file::lock(&file, 6_000));
        drop(holder);
        waiting.join().unwrap().unwrap();
    });
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_file_that_cannot_be_opened_is_named_in_the_error() {
    let folder = empty_folder("cache-key-folder");
    fs::create_dir_all(&folder).unwrap();
    let failed = in_file::key(&folder).unwrap_err();
    assert!(
        matches!(&failed, CacheKeyError::File { path, .. } if *path == folder),
        "{failed:?}"
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn debug_output_hides_the_key() {
    let key = ModuleCacheKey([171; 32]);
    assert_eq!(format!("{key:?}"), "ModuleCacheKey { .. }");
}

#[test]
fn each_error_says_what_failed() {
    let file = CacheKeyError::File {
        path: PathBuf::from("modules.key"),
        error: io::Error::other("disk full"),
    };
    assert!(file.source().is_some());
    for (error, text) in [
        (file, "can't keep the key in modules.key: disk full"),
        (
            CacheKeyError::Random("none".into()),
            "the system's random source failed: none",
        ),
        (CacheKeyError::KeychainLocked, "the keychain is locked"),
        (
            CacheKeyError::NotReplaced,
            "the keychain's item can't be used or replaced by this app",
        ),
        (
            CacheKeyError::Keychain("no default".into()),
            "the keychain failed: no default",
        ),
    ] {
        assert_eq!(error.to_string(), text);
    }
}
