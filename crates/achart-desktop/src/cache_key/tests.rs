use std::cell::{Cell, RefCell};
use std::error::Error as _;
use std::path::PathBuf;
use std::{fs, io, thread};

use super::in_keychain::{ACCOUNT, Added, Found, Items};
use super::{CacheKeyError, ModuleCacheKey, in_file, in_keychain};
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
    keeps_items: bool,
}

impl FakeKeychain {
    fn holding(secret: &[u8], refused: bool) -> Self {
        let keychain = Self::default();
        keychain.put(secret, refused);
        keychain
    }

    fn put(&self, secret: &[u8], refused: bool) {
        self.items_made.set(self.items_made.get() + 1);
        *self.item.borrow_mut() = Some(FakeItem {
            number: self.items_made.get(),
            secret: secret.to_vec(),
            refused,
        });
    }

    fn secret(&self) -> Vec<u8> {
        self.item.borrow().as_ref().unwrap().secret.clone()
    }
}

impl Items for FakeKeychain {
    type Item = u32;

    fn find(&self, service: &str, account: &str) -> Result<Found<u32>, CacheKeyError> {
        assert_eq!((service, account), (SERVICE, ACCOUNT));
        let found = match self.item.borrow().clone() {
            None => Found::Nothing,
            Some(item) if item.refused => Found::Refused(item.number),
            Some(item) => Found::Readable(item.number, item.secret),
        };
        if let Some(key) = self.other_process.take() {
            self.put(&key, false);
        }
        Ok(found)
    }

    fn add(&self, service: &str, account: &str, secret: &[u8]) -> Result<Added, CacheKeyError> {
        assert_eq!((service, account), (SERVICE, ACCOUNT));
        if self.item.borrow().is_some() {
            return Ok(Added::AlreadyThere);
        }
        self.put(secret, false);
        Ok(Added::Yes)
    }

    fn delete(&self, item: u32) {
        if !self.keeps_items {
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
        ("too short", FakeKeychain::holding(&[1; 31], false)),
        ("too long", FakeKeychain::holding(&[1; 33], false)),
        ("another build's", FakeKeychain::holding(&[1; 32], true)),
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
        ("wrong length", FakeKeychain::holding(&[1; 5], false)),
        ("refused", FakeKeychain::holding(&[1; 32], true)),
    ] {
        *keychain.other_process.borrow_mut() = Some([9; 32]);
        let key = in_keychain::key(&keychain, SERVICE).unwrap();
        assert_eq!(key.bytes(), &[9; 32], "{case}");
        assert_eq!(keychain.secret(), [9; 32], "{case}");
    }
}

#[test]
fn an_item_that_cannot_be_replaced_is_an_error() {
    let mut keychain = FakeKeychain::holding(&[1; 32], true);
    keychain.keeps_items = true;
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
fn a_file_of_the_wrong_length_is_replaced() {
    let folder = empty_folder("cache-key-length");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("modules.key");
    for length in [0, 31, 33] {
        fs::write(&path, vec![1; length]).unwrap();
        make_private(&path);
        let key = in_file::key(&path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), key.bytes(), "{length} bytes");
    }
    fs::remove_dir_all(folder).unwrap();
}

#[cfg(unix)]
fn make_private(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(not(unix))]
fn make_private(_path: &std::path::Path) {}

#[cfg(unix)]
#[test]
fn a_file_others_could_read_gets_a_new_key_and_becomes_private() {
    use std::os::unix::fs::PermissionsExt as _;

    let folder = empty_folder("cache-key-private");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("modules.key");
    let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    in_file::key(&path).unwrap();
    assert_eq!(mode(), 0o600, "a new file");
    for open_to in [0o640, 0o604] {
        fs::write(&path, [1; 32]).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(open_to)).unwrap();
        let key = in_file::key(&path).unwrap();
        assert_ne!(key.bytes(), &[1; 32], "{open_to:o}");
        assert_eq!(fs::read(&path).unwrap(), key.bytes(), "{open_to:o}");
        assert_eq!(mode(), 0o600, "{open_to:o}");
    }
    fs::remove_dir_all(folder).unwrap();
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
