use core::hash::Hasher;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use achart_host::Runtime;

use crate::digest::Sha256;
use wasmtime::Config;

use super::{ENTRY, HEADER_LEN, MAGIC, PARTIAL, Sha256Hasher, engine_key, hex, write_atomically};
use crate::{CacheError, WasmtimeRuntime, config};

/// The app's key in these tests.
const KEY: [u8; 32] = [7; 32];

/// Changes the bytes of an entry's file.
type Damage = fn(&mut Vec<u8>);

/// A module that exports a function returning `n`, so each `n` is a module of its own.
fn module(n: u32) -> String {
    format!(r#"(module (func (export "answer") (result i32) (i32.const {n})))"#)
}

/// An empty folder for one test, under the system's temporary folder. It doesn't exist yet.
fn empty_folder(test: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!(
        "achart-host-wasmtime-{test}-{}",
        std::process::id()
    ));
    // Left over from an earlier run that stopped before cleaning up.
    let _missing = fs::remove_dir_all(&folder);
    folder
}

/// A runtime with the app's engine that caches in `folder`, as on one launch.
fn launch(folder: &Path) -> WasmtimeRuntime {
    WasmtimeRuntime::with_cache(folder, &KEY).unwrap()
}

/// A runtime with the app's engine and a cache of `capacity` bytes in `folder`.
fn launch_with_capacity(folder: &Path, capacity: u64) -> WasmtimeRuntime {
    WasmtimeRuntime::with_config(&config(), folder.to_owned(), KEY, capacity).unwrap()
}

/// The path of `module`'s entry in `runtime`'s cache.
fn entry_path(runtime: &WasmtimeRuntime, module: &str) -> PathBuf {
    let cache = runtime.compiler.cache().unwrap();
    cache.entry(module.as_bytes()).path
}

/// What `answer` returns in a fresh instance of `module`, loaded by `runtime`. The modules
/// here have no memory, so they aren't plugins, and wasmtime runs them directly.
fn answer(runtime: &WasmtimeRuntime, module: &str) -> u32 {
    let module = runtime.load(module.as_bytes()).unwrap();
    let mut store = wasmtime::Store::new(runtime.engine(), ());
    store.set_fuel(1_000).unwrap();
    store.set_epoch_deadline(1);
    let instance = wasmtime::Instance::new(&mut store, &module, &[]).unwrap();
    let answer = instance
        .get_typed_func::<(), u32>(&mut store, "answer")
        .unwrap();
    answer.call(&mut store, ()).unwrap()
}

/// The names of the files in `folder`, sorted.
fn files(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The path of the one entry in `folder`.
fn only_entry(folder: &Path) -> PathBuf {
    let names = files(folder);
    assert_eq!(names.len(), 1, "one entry in {names:?}");
    folder.join(&names[0])
}

/// Sets the modification time of the file at `path`, which the cache reads as when it was used.
fn set_modified(path: &Path, time: SystemTime) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

/// A time long before any test runs.
fn long_ago() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000)
}

#[test]
fn a_later_launch_loads_the_module_without_compiling_it() {
    let folder = empty_folder("hit");
    let first = launch(&folder);
    assert_eq!(
        answer(&first, &module(7)),
        7,
        "the first launch runs the module"
    );
    assert_eq!(first.compile_count(), 1, "the first launch compiles it");

    let second = launch(&folder);
    assert_eq!(answer(&second, &module(7)), 7, "the cached module runs");
    assert_eq!(
        second.compile_count(),
        0,
        "the second launch compiles nothing"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_runtime_without_a_cache_compiles_every_time() {
    let runtime = WasmtimeRuntime::new().unwrap();
    assert_eq!(answer(&runtime, &module(1)), 1, "the module runs");
    assert_eq!(answer(&runtime, &module(1)), 1, "and again");
    assert_eq!(runtime.compile_count(), 2, "each load compiled");
}

#[test]
fn a_compiler_on_another_thread_fills_the_cache() {
    let folder = empty_folder("compiler");
    let runtime = launch(&folder);
    let compiler = runtime.compiler();
    let wasm = module(8);
    std::thread::spawn(move || compiler.compile_ahead(wasm.as_bytes()))
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(
        runtime.compile_count(),
        1,
        "the runtime counts its compiler's work"
    );
    assert!(
        format!("{:?}", runtime.compiler()).contains("cached: true"),
        "the compiler has a cache"
    );

    let next = launch(&folder);
    assert_eq!(answer(&next, &module(8)), 8, "the module runs");
    assert_eq!(next.compile_count(), 0, "the next launch compiled nothing");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_changed_module_is_compiled() {
    let folder = empty_folder("changed-module");
    let _first = answer(&launch(&folder), &module(1));

    let second = launch(&folder);
    assert_eq!(answer(&second, &module(2)), 2, "the new module runs");
    assert_eq!(second.compile_count(), 1, "the new module was compiled");
    assert_eq!(files(&folder).len(), 2, "both modules are kept");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn another_engine_compiles_and_keeps_the_old_engines_entries() {
    let folder = empty_folder("changed-config");
    let _first = answer(&launch(&folder), &module(1));
    let old = only_entry(&folder);

    let mut other = config();
    other.consume_fuel(false);
    let runtime = WasmtimeRuntime::with_config(&other, folder.clone(), KEY, u64::MAX).unwrap();
    let _module = runtime.load(module(1).as_bytes()).unwrap();
    assert_eq!(
        runtime.compile_count(),
        1,
        "the other engine compiled the module"
    );
    assert!(
        old.exists(),
        "the first engine's entry stays for its next launch"
    );
    assert_eq!(files(&folder).len(), 2, "each engine has its entry");

    let first_again = launch(&folder);
    let _answer = answer(&first_again, &module(1));
    assert_eq!(
        first_again.compile_count(),
        0,
        "the first engine still hits"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_entry_signed_with_another_key_is_compiled_again() {
    let folder = empty_folder("other-key");
    let _first = answer(&launch(&folder), &module(1));

    let other = WasmtimeRuntime::with_cache(&folder, &[8; 32]).unwrap();
    assert_eq!(answer(&other, &module(1)), 1, "the module runs");
    assert_eq!(other.compile_count(), 1, "the entry wasn't trusted");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_damaged_entry_is_compiled_again_and_replaced() {
    let damages: [(&str, Damage); 8] = [
        ("an empty file", Vec::clear),
        ("a truncated file", |bytes| bytes.truncate(bytes.len() / 2)),
        ("a header cut short", |bytes| bytes.truncate(HEADER_LEN - 1)),
        ("a changed compiled byte", |bytes| {
            *bytes.last_mut().unwrap() ^= 1;
        }),
        ("another format", |bytes| bytes[MAGIC.len() - 2] ^= 1),
        ("another engine's key", |bytes| bytes[MAGIC.len()] ^= 1),
        ("another module's key", |bytes| bytes[MAGIC.len() + 32] ^= 1),
        ("a changed HMAC", |bytes| bytes[HEADER_LEN - 1] ^= 1),
    ];
    for (case, damage) in damages {
        let folder = empty_folder("damaged");
        let _first = answer(&launch(&folder), &module(3));
        let entry = only_entry(&folder);
        let mut bytes = fs::read(&entry).unwrap();
        damage(&mut bytes);
        fs::write(&entry, &bytes).unwrap();

        let second = launch(&folder);
        assert_eq!(answer(&second, &module(3)), 3, "{case}: the module runs");
        assert_eq!(second.compile_count(), 1, "{case}: compiled again");
        let third = launch(&folder);
        let _third = answer(&third, &module(3));
        assert_eq!(
            third.compile_count(),
            0,
            "{case}: the entry was written again"
        );
        fs::remove_dir_all(&folder).unwrap();
    }
}

#[test]
fn signed_bytes_that_dont_load_are_compiled_again() {
    let folder = empty_folder("not-a-module");
    let runtime = launch(&folder);
    let cache = runtime.compiler.cache().unwrap();
    let entry = cache.entry(module(4).as_bytes());
    let file = entry.encode(b"not compiled code");
    assert!(
        entry.load(runtime.engine(), &file).is_none(),
        "the signed bytes pass the checks and wasmtime refuses them"
    );
    write_atomically(&entry.path, &file).unwrap();

    assert_eq!(answer(&runtime, &module(4)), 4, "the module runs");
    assert_eq!(runtime.compile_count(), 1, "it was compiled");
    assert_ne!(
        fs::read(&entry.path).unwrap(),
        file,
        "the entry holds the compiled module now"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn another_modules_entry_under_this_modules_name_is_refused() {
    let folder = empty_folder("swapped");
    let runtime = launch(&folder);
    let _five = answer(&runtime, &module(5));
    let five = only_entry(&folder);
    fs::copy(&five, entry_path(&runtime, &module(6))).unwrap();

    let second = launch(&folder);
    assert_eq!(
        answer(&second, &module(6)),
        6,
        "the module named runs, not the copied one"
    );
    assert_eq!(second.compile_count(), 1, "it was compiled");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn the_entries_used_least_recently_go_when_the_cache_is_full() {
    // The sizes of the three entries, from a cache with room for all of them.
    let probe = empty_folder("evict-probe");
    let runtime = launch(&probe);
    let mut sizes = Vec::new();
    for n in 1..=3 {
        let _answer = answer(&runtime, &module(n));
        sizes.push(
            fs::metadata(entry_path(&runtime, &module(n)))
                .unwrap()
                .len(),
        );
    }
    fs::remove_dir_all(&probe).unwrap();

    let folder = empty_folder("evict");
    // Room for modules 1 and 3 exactly, so evicting module 2 is enough.
    let capacity = sizes[0] + sizes[2];
    let first = launch_with_capacity(&folder, capacity);
    let _one = answer(&first, &module(1));
    let _two = answer(&first, &module(2));
    let entry = |n| entry_path(&first, &module(n));
    // Module 1 was written before module 2, and is then used after it.
    set_modified(&entry(1), long_ago());
    set_modified(&entry(2), long_ago() + Duration::from_secs(1));

    let second = launch_with_capacity(&folder, capacity);
    let _one = answer(&second, &module(1));
    assert_eq!(second.compile_count(), 0, "module 1 came from the cache");
    let _three = answer(&second, &module(3));
    assert!(entry(1).exists(), "the entry used last stays");
    assert!(!entry(2).exists(), "the entry used least recently went");
    assert!(entry(3).exists(), "the entry just written stays");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_module_the_size_of_the_cache_is_kept() {
    let probe = empty_folder("exact-probe");
    let _answer = answer(&launch(&probe), &module(1));
    let size = fs::metadata(only_entry(&probe)).unwrap().len();
    fs::remove_dir_all(&probe).unwrap();

    let folder = empty_folder("exact");
    let _first = answer(&launch_with_capacity(&folder, size), &module(1));
    let second = launch_with_capacity(&folder, size);
    let _second = answer(&second, &module(1));
    assert_eq!(
        second.compile_count(),
        0,
        "the entry was kept and read back"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_module_larger_than_the_cache_isnt_kept() {
    let folder = empty_folder("too-large");
    let runtime = launch_with_capacity(&folder, HEADER_LEN as u64);
    let _answer = answer(&runtime, &module(1));
    assert_eq!(files(&folder), Vec::<String>::new(), "nothing was written");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn opening_the_cache_removes_only_old_partial_files() {
    let folder = empty_folder("partial");
    fs::create_dir_all(&folder).unwrap();
    let old = format!("0123456789abcdef-{}.12.0.{PARTIAL}", "0".repeat(64));
    let fresh = format!("0123456789abcdef-{}.13.0.{PARTIAL}", "0".repeat(64));
    let other_engine = format!("0123456789abcdef-{}.{ENTRY}", "0".repeat(64));
    for name in [&old, &fresh, &other_engine] {
        fs::write(folder.join(name), b"bytes").unwrap();
    }
    set_modified(&folder.join(&old), long_ago());
    fs::write(folder.join("notes.txt"), b"mine").unwrap();

    let _runtime = launch(&folder);
    let mut kept = vec![fresh, other_engine, "notes.txt".to_owned()];
    kept.sort();
    assert_eq!(files(&folder), kept, "only the old partial file went");
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_folder_that_cant_be_created_is_an_error() {
    let folder = empty_folder("not-a-folder");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("file");
    fs::write(&file, b"").unwrap();

    let cache = file.join("cache");
    let error = WasmtimeRuntime::with_cache(&cache, &KEY).unwrap_err();
    let CacheError::Folder { path, .. } = &error else {
        panic!("not a folder error: {error:?}");
    };
    assert_eq!(path, &cache, "the error names the folder");
    assert!(
        error
            .to_string()
            .starts_with(&format!("the module cache {}: ", cache.display())),
        "the message: {error}"
    );
    assert!(
        std::error::Error::source(&error).is_some(),
        "it has a cause"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_runtime_error_reads_as_the_plugin_error() {
    let error = CacheError::Runtime(achart_host::PluginError::OutOfFuel);
    assert_eq!(
        error.to_string(),
        achart_host::PluginError::OutOfFuel.to_string(),
        "the message"
    );
    assert!(
        std::error::Error::source(&error).is_some(),
        "it has a cause"
    );
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_the_cache() {
    use std::os::unix::fs::PermissionsExt as _;

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let created = empty_folder("private-new").join("cache");
    let _answer = answer(&launch(&created), &module(1));
    assert_eq!(mode(&created), 0o700, "a folder the cache created");
    assert_eq!(mode(&only_entry(&created)), 0o600, "the entry");
    fs::remove_dir_all(created.parent().unwrap()).unwrap();

    let existing = empty_folder("private-old");
    fs::create_dir_all(&existing).unwrap();
    fs::set_permissions(&existing, fs::Permissions::from_mode(0o755)).unwrap();
    let _runtime = launch(&existing);
    assert_eq!(mode(&existing), 0o700, "a folder that was there");
    fs::remove_dir_all(&existing).unwrap();
}

#[cfg(unix)]
#[test]
fn a_file_or_link_at_the_folders_path_is_refused_and_left_alone() {
    use std::os::unix::fs::PermissionsExt as _;

    let folder = empty_folder("path-is-a-file");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("cache");
    fs::write(&file, b"mine").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let link = folder.join("link");
    let target = folder.join("shared");
    fs::create_dir(&target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    for (case, path) in [("a file", &file), ("a link", &link)] {
        let error = WasmtimeRuntime::with_cache(path, &KEY).unwrap_err();
        let CacheError::Folder { error, .. } = error else {
            panic!("{case}: not a folder error: {error:?}");
        };
        assert_eq!(
            error.kind(),
            std::io::ErrorKind::NotADirectory,
            "{case}: the error"
        );
    }
    assert_eq!(mode(&file), 0o644, "the file's permissions are unchanged");
    assert_eq!(
        mode(&target),
        0o755,
        "the link's target's permissions are unchanged"
    );
    fs::remove_dir_all(&folder).unwrap();
}

#[cfg(unix)]
#[test]
fn a_folder_that_cant_be_created_in_a_read_only_parent_is_refused() {
    use std::os::unix::fs::PermissionsExt as _;

    let parent = empty_folder("read-only-parent");
    fs::create_dir_all(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
    let result = WasmtimeRuntime::with_cache(parent.join("cache"), &KEY);
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
    let Err(CacheError::Folder { error, .. }) = result else {
        panic!("the folder was made: {result:?}");
    };
    assert_eq!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied,
        "the error"
    );
    fs::remove_dir_all(&parent).unwrap();
}

#[test]
fn the_engine_key_names_the_engines_settings() {
    let engine = |config: &Config| wasmtime::Engine::new(config).unwrap();
    let key = engine_key(&engine(&config()));
    assert_eq!(key, engine_key(&engine(&config())), "the same settings");
    let mut no_epochs = config();
    no_epochs.epoch_interruption(false);
    assert_ne!(key, engine_key(&engine(&no_epochs)), "other settings");
}

#[test]
fn the_hasher_feeds_sha256() {
    let mut hasher = Sha256Hasher(Sha256::new());
    hasher.write(b"abc");
    let hash = Sha256::of(b"abc");
    assert_eq!(
        hasher.finish(),
        u64::from_le_bytes(*hash.first_chunk().unwrap()),
        "the first 8 bytes of the hash"
    );
    assert_eq!(hasher.0.finish(), hash, "the whole hash");
}

#[test]
fn hex_writes_two_lower_case_digits_a_byte() {
    assert_eq!(hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff", "four bytes");
    assert_eq!(hex(&[]), "", "no bytes");
}
