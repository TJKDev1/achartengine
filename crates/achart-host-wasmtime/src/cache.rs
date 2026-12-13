//! Compiled modules kept in a folder between launches, so a launch after the first doesn't
//! compile its plugins again (ADR 0071).
//!
//! Each entry is a file named after the engine it was compiled for and the SHA-256 of the
//! module's source. The file holds a header, then what [`Module::serialize`] wrote:
//!
//! | Bytes | What |
//! |-------|------|
//! | 15 | [`MAGIC`] |
//! | 32 | the engine's key, from [`engine_key`] |
//! | 32 | the SHA-256 of the module's source |
//! | 32 | the HMAC-SHA256, under the app's key, of the bytes above and the compiled bytes |
//! | rest | the compiled bytes |
//!
//! An entry loads only when its header names what the runtime is loading and its HMAC holds, so
//! a file that is truncated, damaged, written for another module or engine, or written without
//! the app's key is removed and the module compiled again.

use core::fmt::Write as _;
use core::hash::{Hash, Hasher};
use core::sync::atomic::{AtomicU64, Ordering};
use core::time::Duration;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::digest::{HmacSha256, Sha256};
use wasmtime::{Engine, Module};

/// The most the module cache keeps, in bytes: 256 MiB. Cranelift's output for one of the
/// first-party plugins is 1 to 5 MiB, so this holds the bundled plugins and some 50 more. When a
/// write takes the folder past it, the entries used least recently go first.
pub const MODULE_CACHE_BYTES: u64 = 256 << 20;

/// What every entry starts with. The digit is the format's version: a new format changes it,
/// which changes every engine's key, so entries in the old format are never read.
const MAGIC: &[u8] = b"achart cwasm 1\n";
/// The length of the header before the compiled bytes: the magic, two keys and the HMAC.
const HEADER_LEN: usize = MAGIC.len() + 3 * 32;
/// The extension of an entry.
const ENTRY: &str = "cwasm";
/// The extension of a file an entry is written to before it's renamed into place.
const PARTIAL: &str = "partial";
/// How many hex digits of the engine's key start an entry's name. Two engines that share them
/// only find each other's entries refused by the header.
const ENGINE_PREFIX: usize = 16;
/// How old a partial file must be before opening the cache removes it. A launch writes an entry
/// within seconds of creating its partial file, so one this old was left by a crash, not by
/// another launch still writing.
const STALE_PARTIAL: Duration = Duration::from_hours(1);

/// Numbers this process's partial files, so two writes of one entry from two threads don't
/// share a file.
static PARTIALS: AtomicU64 = AtomicU64::new(0);

/// A folder of compiled modules for one engine.
pub(crate) struct ModuleCache {
    folder: PathBuf,
    /// What an entry's header must hold for this engine, from [`engine_key`].
    engine_key: [u8; 32],
    /// The app's secret, which signs every entry.
    key: [u8; 32],
    /// The most the folder's entries may take, in bytes.
    capacity: u64,
}

impl ModuleCache {
    /// The cache in `folder` for `engine`, signed with `key`, creating the folder if it's
    /// missing and making it private to the current user. Partial files a crash left are
    /// removed.
    ///
    /// # Errors
    ///
    /// If the folder can't be created or its permissions set.
    pub(crate) fn open(
        folder: PathBuf,
        engine: &Engine,
        key: [u8; 32],
        capacity: u64,
    ) -> io::Result<Self> {
        make_private_folder(&folder)?;
        let cache = Self {
            folder,
            engine_key: engine_key(engine),
            key,
            capacity,
        };
        cache.remove_stale_partials();
        Ok(cache)
    }

    /// The entry for the module whose source is `wasm`.
    pub(crate) fn entry(&self, wasm: &[u8]) -> Entry<'_> {
        let module_key = Sha256::of(wasm);
        let name = format!("{}-{}.{ENTRY}", self.engine_prefix(), hex(&module_key));
        Entry {
            path: self.folder.join(name),
            cache: self,
            module_key,
        }
    }

    /// Removes the partial files older than [`STALE_PARTIAL`], which a crash left. Entries of
    /// other engines stay: another build of the app, such as a beta beside the stable one, may
    /// read them, and eviction takes them once they're the least recently used.
    fn remove_stale_partials(&self) {
        let Ok(names) = self.file_names() else {
            return;
        };
        let cutoff = now().checked_sub(STALE_PARTIAL);
        for name in names {
            if !name.ends_with(&format!(".{PARTIAL}")) {
                continue;
            }
            let path = self.folder.join(name);
            let modified = fs::metadata(&path).and_then(|metadata| metadata.modified());
            if let (Ok(modified), Some(cutoff)) = (modified, cutoff)
                && modified < cutoff
            {
                let _gone = fs::remove_file(path);
            }
        }
    }

    /// Removes the entries used least recently until the folder's entries fit the cache's
    /// capacity. `kept`, the entry just written, stays.
    fn evict(&self, kept: &Path) {
        let Ok(mut entries) = self.entries() else {
            return;
        };
        let mut total: u64 = entries.iter().map(|entry| entry.len).sum();
        // The name breaks ties, so the order doesn't depend on how the folder lists its files.
        entries.sort_by(|a, b| (a.used, &a.path).cmp(&(b.used, &b.path)));
        for entry in entries {
            if total <= self.capacity {
                break;
            }
            if entry.path != kept && fs::remove_file(&entry.path).is_ok() {
                total = total.saturating_sub(entry.len);
            }
        }
    }

    /// What this engine's entries' names start with.
    fn engine_prefix(&self) -> String {
        let mut prefix = hex(&self.engine_key);
        prefix.truncate(ENGINE_PREFIX);
        prefix
    }

    /// Every entry in the folder, of any engine, with its size and when it was last used. An
    /// entry whose metadata doesn't read is left out, so it stays.
    fn entries(&self) -> io::Result<Vec<Stored>> {
        let mut entries = Vec::new();
        for name in self.file_names()? {
            if !name.ends_with(&format!(".{ENTRY}")) {
                continue;
            }
            let path = self.folder.join(name);
            let Ok(metadata) = fs::metadata(&path) else {
                continue;
            };
            let Ok(used) = metadata.modified() else {
                continue;
            };
            entries.push(Stored {
                used,
                len: metadata.len(),
                path,
            });
        }
        Ok(entries)
    }

    /// The names of the files in the folder that are UTF-8, which every name the cache writes
    /// is.
    fn file_names(&self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(&self.folder)? {
            if let Ok(name) = entry?.file_name().into_string() {
                names.push(name);
            }
        }
        Ok(names)
    }
}

/// An entry of the folder, for [`ModuleCache::evict`].
struct Stored {
    path: PathBuf,
    len: u64,
    /// When it was written or last read: its file's modification time.
    used: SystemTime,
}

/// One module's place in the cache, which may hold no file yet.
pub(crate) struct Entry<'a> {
    cache: &'a ModuleCache,
    /// The SHA-256 of the module's source.
    module_key: [u8; 32],
    path: PathBuf,
}

impl Entry<'_> {
    /// The module compiled earlier, or `None` if there's no entry or it doesn't load, in which
    /// case its file is removed. A hit marks the entry as used now, for [`ModuleCache::evict`].
    pub(crate) fn read(&self, engine: &Engine) -> Option<Module> {
        let file = read_at_most(&self.path, self.cache.capacity).ok()?;
        if let Some(module) = self.load(engine, &file) {
            mark_used(&self.path);
            return Some(module);
        }
        let _gone = fs::remove_file(&self.path);
        None
    }

    /// Keeps `module`, compiled from this entry's source, then evicts what the cache has no
    /// room for. A module that doesn't serialize, is larger than the cache, or whose file can't
    /// be written isn't kept: the next launch compiles it again.
    pub(crate) fn write(&self, module: &Module) {
        let Ok(compiled) = module.serialize() else {
            return;
        };
        let file = self.encode(&compiled);
        if u64::try_from(file.len()).map_or(true, |len| len > self.cache.capacity) {
            return;
        }
        if write_atomically(&self.path, &file).is_ok() {
            self.cache.evict(&self.path);
        }
    }

    /// Loads the module in `file`, the bytes of this entry's file, if the file passes every
    /// check. This is the crate's only `unsafe`: the checks and the load share this function and
    /// this buffer, so no path reaches [`Module::deserialize`] with bytes that weren't checked.
    #[expect(
        unsafe_code,
        reason = "loading a compiled module is unsafe in wasmtime; the safety argument is ADR 0071"
    )]
    fn load(&self, engine: &Engine, file: &[u8]) -> Option<Module> {
        let compiled = self.verified(file)?;
        // SAFETY: wasmtime requires the bytes to be the unchanged output of `Module::serialize`.
        // `compiled` is a slice of `file`, which was read whole into memory, so no other process
        // can change it between the check and the load. `verified` returned it only if the
        // header names this engine and this module and the HMAC under the app's key holds for
        // the header and `compiled`, so this cache wrote it, with the key, for this module on an
        // engine with the same settings. Only code that can read the key can forge it, and the
        // app keeps the key where other code can't read it without the user's consent
        // (ADR 0071). wasmtime then checks its version and the engine's settings again and
        // refuses bytes from another one with an error.
        unsafe { Module::deserialize(engine, compiled) }.ok()
    }

    /// The compiled bytes of `file`, or `None` if its header isn't this entry's or its HMAC
    /// doesn't hold.
    fn verified<'b>(&self, file: &'b [u8]) -> Option<&'b [u8]> {
        let (header, compiled) = file.split_at_checked(HEADER_LEN)?;
        let (names, tag) = header.split_last_chunk::<32>()?;
        if names != self.names().as_slice() {
            return None;
        }
        let mut mac = HmacSha256::new(&self.cache.key);
        mac.update(names);
        mac.update(compiled);
        mac.verify(tag).then_some(compiled)
    }

    /// The header for `compiled`, then `compiled`.
    fn encode(&self, compiled: &[u8]) -> Vec<u8> {
        let mut file = self.names();
        let mut mac = HmacSha256::new(&self.cache.key);
        mac.update(&file);
        mac.update(compiled);
        file.extend_from_slice(&mac.finish());
        file.extend_from_slice(compiled);
        file
    }

    /// The part of the header before the HMAC: the magic, the engine's key and the module's.
    fn names(&self) -> Vec<u8> {
        [MAGIC, &self.cache.engine_key, &self.module_key].concat()
    }
}

/// What an entry's header must hold for `engine`: a SHA-256 of [`MAGIC`] and wasmtime's
/// compatibility hash of the engine. That hash covers what changes the compiled code: the
/// target and Cranelift's settings, the CPU features it compiles for, the engine's `Config`,
/// such as fuel metering, and wasmtime's version.
fn engine_key(engine: &Engine) -> [u8; 32] {
    let mut hasher = Sha256Hasher(Sha256::new());
    hasher.write(MAGIC);
    engine.precompile_compatibility_hash().hash(&mut hasher);
    hasher.0.finish()
}

/// Feeds what a [`Hash`] writes to a SHA-256, so a key made from wasmtime's compatibility hash
/// is as wide as the module's.
struct Sha256Hasher(Sha256);

impl Hasher for Sha256Hasher {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The first 8 bytes of the hash so far, little-endian. Only [`engine_key`] reads the
    /// hasher, and it takes all 32.
    fn finish(&self) -> u64 {
        let hash = self.0.clone().finish();
        let mut first = [0; 8];
        first.copy_from_slice(hash.first_chunk::<8>().unwrap_or(&[0; 8]));
        u64::from_le_bytes(first)
    }
}

/// Creates `folder` if it's missing and, on Unix, lets only the current user read, write or
/// list it, whether it was there or not. On Windows the folder keeps the permissions of the
/// user's folder it's created in.
///
/// A file or a symbolic link at `folder` is refused with [`io::ErrorKind::NotADirectory`],
/// before anything changes it. A link could point the cache at a folder other users share, and
/// setting its permissions would change the target's. Links further up the path are followed,
/// since a home folder is often reached through one.
fn make_private_folder(folder: &Path) -> io::Result<()> {
    create_folder(folder)?;
    if !fs::symlink_metadata(folder)?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Creates `folder` and its parents if they're missing. Whatever is at `folder` already stays,
/// for [`make_private_folder`] to check.
fn create_folder(folder: &Path) -> io::Result<()> {
    if let Some(parent) = folder.parent() {
        fs::create_dir_all(parent)?;
    }
    // Created private on Unix, so there's no moment when others can open it.
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt as _;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    match builder.create(folder) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => Err(error),
        Ok(()) | Err(_) => Ok(()),
    }
}

/// The bytes of the file at `path`, or an error if it holds more than `limit` bytes.
fn read_at_most(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > limit) {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// Writes `bytes` to a partial file beside `path` and renames it over `path`, so a reader finds
/// the old entry, the new one, or none. The partial file is named
/// `<entry name without extension>.<process id>.<number>.partial`, so no two writes share one.
///
/// The file isn't flushed to disk before the rename: a power cut can leave the new name on a
/// file whose data never arrived, and the header's HMAC refuses that file on the next read.
fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let number = PARTIALS.fetch_add(1, Ordering::Relaxed);
    let partial = path.with_extension(format!("{}.{number}.{PARTIAL}", std::process::id()));
    // A partial file this call didn't create isn't this call's to remove.
    let file = create_private(&partial)?;
    let written = write_and_close(file, bytes).and_then(|()| fs::rename(&partial, path));
    if written.is_err() {
        let _gone = fs::remove_file(&partial);
    }
    written
}

/// Creates a new file at `path`, which on Unix only the current user can read.
fn create_private(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// Writes `bytes` to `file` and closes it, since Windows can't rename a file that's open.
fn write_and_close(mut file: File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)
}

/// Sets the entry's modification time to now, which [`ModuleCache::evict`] reads as when it
/// was last used. A failure leaves the entry older than it is, so it's evicted sooner.
fn mark_used(path: &Path) {
    if let Ok(file) = File::options().write(true).open(path) {
        let _unchanged = file.set_modified(now());
    }
}

/// The wall clock's time, for the ages of the cache's files.
#[expect(
    clippy::disallowed_methods,
    reason = "the cache orders and ages its files by the clock; no plugin sees the time"
)]
fn now() -> SystemTime {
    SystemTime::now()
}

/// `bytes` as lower-case hex digits.
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        // Writing to a `String` can't fail.
        let _infallible = write!(text, "{byte:02x}");
    }
    text
}

#[cfg(test)]
mod tests;
