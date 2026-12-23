# 0071: Keeping compiled plugin modules between launches

- Status: accepted
- Date: 2026-12-13
- Issue: #415
- Work: #422 keeps the cache's key in the keychain; #988 moves it to the data protection
  keychain once the app is signed
- Amends: [ADR 0059](0059-plugin-installs-and-grants.md) (an install compiles the plugin ahead
  of the next launch)

## Context

[ADR 0070](0070-performance-budgets.md) gives the desktop host 500 ms from start to the first
chart on a launch after the first, and assumes that such a launch doesn't compile its plugins
again. `WasmtimeRuntime::load` called `Module::new` on every launch. On the reference machine,
with other builds running, Cranelift took 404 ms to compile the SMA plugin as the tests build it,
9.1 MB of WebAssembly, so two plugins would spend the whole budget before the first frame.

wasmtime can write a compiled module out with `Module::serialize` and load it back with
`Module::deserialize`, which skips Cranelift. Loading is `unsafe`: the bytes hold machine code
that runs as it is, so wasmtime's sandbox holds only if they are what `serialize` wrote for a
compatible engine. The workspace denies `unsafe_code` (CONTRIBUTING), so using it is a decision
of its own, and so is who may write the bytes.

## Options

1. **wasmtime's `cache` feature**, which keeps compiled modules in a folder from a TOML config
   file and cleans it up on a background thread. It adds dependencies to the build, among them
   `zstd`, `toml`, `directories` and `postcard`, a config format of its own, and a thread the
   app doesn't control. It reads its files with the same `unsafe` load and doesn't sign them.
2. **A cache of our own, on `Module::serialize` and `Module::deserialize`**, in a folder the app
   passes in, with each entry signed by a key the app passes in. It needs SHA-256 and
   HMAC-SHA256, from the `sha2` and `hmac` crates `achart-host` already builds for the secrets'
   signatures (ADR 0026).
3. **The compiled module beside `plugin.wasm` in the plugin's install folder** (ADR 0059),
   written at install. The bundled plugins aren't installed there, the install folder is user
   data that a backup or a sync can carry to a machine with other CPU features, and the
   compiled code would still need the checks of option 2.

## Decision

Option 2. `WasmtimeRuntime::with_cache(folder, key)` makes a runtime that keeps each module it
compiles in `folder`, and the app passes it to `Host::with_runtime`. The folder belongs in the
user's local cache folder and holds nothing else, such as `~/Library/Caches/<app>/modules` on
macOS, `$XDG_CACHE_HOME/<app>/modules` on Linux and `%LOCALAPPDATA%\<app>\modules` on Windows;
the engine reads no environment variable or platform folder, as ADR 0059 settled for installs.
It doesn't go in a workspace, which may be copied to another machine. If the folder can't be
created or made private, `with_cache` returns `CacheError::Folder`, and the app chooses what to
do. The demo reports it and runs on `WasmtimeRuntime::new`, which compiles every module, since a
slower start beats none.

**The key.** An entry is named after the engine it was compiled for and the module's source:
the first 16 hex digits of the engine's key, then the SHA-256 of the `.wasm`, then `.cwasm`.
The engine's key is a SHA-256 of the cache's format version and of wasmtime's
`Engine::precompile_compatibility_hash`, which covers wasmtime's version, the target, the CPU
features Cranelift compiles for, Cranelift's settings and the engine's `Config`, such as fuel
metering and epochs. A new wasmtime, a changed `Config` or a new format gives every module a new
name. wasmtime doesn't promise that the compatibility hash is the same across Rust versions, so
an app built with another Rust may name its entries differently. That costs hits, never safety,
since the header and wasmtime's own check still have to pass.

**The file.** An entry holds a header and then what `serialize` wrote: the magic
`achart cwasm 1` and a line break, the engine's key, the module's SHA-256, and an HMAC-SHA256
under the app's key of everything before it and the compiled bytes. A load reads the whole file
into memory, checks the header against what it is loading and the HMAC against the file, and
calls `Module::deserialize` on the same bytes in memory. A file that fails a check, or that
wasmtime refuses, is removed, and the module is compiled and written again.
`Module::deserialize_file` would map the file instead of reading it, but then another process
could change the bytes between the check and the load.

**Writes.** An entry is written to `<prefix>-<hash>.<process id>.<number>.partial` beside it,
where the number counts the process's writes, and renamed over it, so a reader finds the old
entry, the new one or none, and no two writes share a partial file. A write removes its partial
file if the write or the rename fails, and never one it didn't create. The file isn't flushed to
disk before the rename, as `FileStorage` flushes a store: a power cut can leave the new name on a
file whose data never arrived, and the HMAC refuses that file, which only costs a compile.
Opening the cache removes partial files more than an hour old, which a crash left; a launch
writing one finishes within seconds. It keeps entries of other engines, since a beta beside the
stable app, a shared home folder or a tool with another `Config` may still read them, and
eviction takes them once they are the least recently used.

**The folder.** On Unix the cache creates the folder as `0700`, sets an existing one to `0700`
each time it opens it, and creates each entry as `0600`. A file or a symbolic link at the
folder's path is refused, as `CacheError::Folder` with `NotADirectory`, and left as it was: a
link could point the cache at a folder other users share, and setting its permissions would
change the target's. Links further up the path are followed, since a home folder is often
reached through one. On Windows the folder keeps the access
list of the user's `AppData` folder it's created in, which only the user and administrators can
write.

**The threat, and why the `unsafe` load is sound.** The checks make sure that `deserialize` sees
the unchanged output of `serialize` for the same module on an engine with the same settings,
written by code that held the app's key, which is what wasmtime requires. A damaged, truncated
or half-written file fails the HMAC, a file renamed to another module's name fails the module's
hash, and a file from another wasmtime or `Config` fails the engine's key, and wasmtime checks
its version and settings again on top.

The attacker that matters is other code running as the same user. Folder permissions don't stop
it, since it can write what the user can. On macOS a signed app with the hardened runtime is
protected from such code: it can't inject into the app, and keychain items and privacy grants
tied to the app's signature, such as the secrets of ADR 0026, are out of its reach. Without a
signature on the cache, writing an entry would give it native code inside the signed app, as
Electron's V8 code cache did. So each entry is signed with an HMAC under a key of 32 random
bytes that the app makes once per install and keeps where such code can't read it without the
user's consent: the macOS keychain, in an item tied to the app's signature. "What the keychain
doesn't stop" below says where that falls short.

On Windows, other code running as the user can read the app's memory and anything the app can,
the key included. On Linux the Secret Service doesn't keep one app's secrets from another's, and
other code running as the user can start the app with `LD_PRELOAD` or edit its launcher. A macOS
build without the hardened runtime, such as every unsigned or ad hoc signed one, can be started
with `DYLD_INSERT_LIBRARIES` in the same way, and the code inside it reads the key as the app.
In all three, the cache gives such code nothing it didn't have.

**Where the key is kept** (#422). An app gets its key from `module_cache_key(service, file)` in
`achart-desktop`. The first call makes 32 bytes from the system's random source, and later calls
return them. The key's type hides the bytes from `Debug`, and no error holds them.

On macOS the key is in the user's default keychain, a file keychain that is their login keychain
unless they chose another, in an item named by `service`. The system lets only the program that
added an item read it, and asks the user before another may. It knows a program by its signature.
Every version of an app signed with the same certificate is one program, so an update keeps the
key. An unsigned or ad hoc signed build, such as Cargo's, is known only by its hash, so a rebuilt
one is another program.

The call shows no dialog, with the one exception below. It turns the keychain's dialogs off with
`disable_user_interaction`, which works for the whole process: until the call returns, and for
about 5 seconds after, another thread's use of the keychain that needs a dialog is refused. So the
app makes the call at the start, before other code uses the keychain. One thread at a time makes
it, and dialogs stay off after it if the app had them off. There is no narrower way for a file
keychain, because the setting for a single request, `kSecUseAuthenticationUI`, only covers the
data protection keychain.

A locked keychain can still ask for its password with dialogs off, if other code in the process
opened it while they were on. So the call reads the lock state before it uses the keychain, which
asks nothing, and returns `KeychainLocked`. Only a keychain that locks in the moment after that
could ask.

An item the app can't read, or one that holds no key, is deleted, and a new key takes its place.
That costs compiling each plugin once more, where an error would leave a rebuilt app without
its cache on every start until someone deleted the item by hand. Builds with different
signatures replace each other's key, so a beta or a developer build needs a `service` of its own.
A locked keychain answers a read with the same error as another program's item, so after a
refusal the call reads the lock state again, and never deletes an item of a locked keychain.

Adding an item fails if there is one, so of two processes that start for the first time at once,
the second reads the first one's key. A process deletes only the item it looked up before it
read, never one that took its place.

After an error the app runs without the cache, as it does without a cache folder. It doesn't keep
the key in a file on macOS, where other programs could read it. The demo does the same.

On Windows and Linux the key is in `file`, since a keychain there wouldn't keep it from other code
running as the user. The process locks the file while it reads or writes the key, so two first
starts end up with one key. It waits for that lock for 2 seconds at most and then returns an
error, since another user who can read the file could hold it for good. On Windows the file is as private as the folder the app puts it in.
On Unix it is `0600`. A link, and a file that belongs to another user, such as one a run with
`sudo` left behind, are refused. A file that other users could read is deleted and a new one made
with a new key, since they may still have the old one open. A key of 32 zero bytes counts as none:
a power cut between the write and the sync can leave a file with its length but not its bytes.

**What the keychain doesn't stop.** It keeps the key from other programs only in an app that is
signed with the hardened runtime and library validation. Without them, another program can run its
code inside the app, as above.

In a signed app it still doesn't stop another program from replacing the key. Any program running
as the user may delete the item and add one with a key it chose, open to every program or to this
app, and the app reads that key as its own. We tried this with the `security` tool and an unsigned
build. Such a program can then sign entries that the app loads. The data protection keychain
closes this, since it keeps an item for the apps of one developer's signature, and other programs
can't add to it. It needs a signed app with a `keychain-access-groups` entitlement, so it waits
for the app to be signed (#988). Until then the signature on an entry stops damaged files, and
programs that write into the cache folder without going after the key too.

The `unsafe` load is in one function, `Entry::load`, which checks a file's bytes and loads them
from the same buffer, so no path reaches `deserialize` with bytes it didn't check. It has a
`SAFETY` comment giving this argument and `#[expect(unsafe_code)]` on that function alone. The
rest of the crate stays under the workspace's `deny`.

**The cap and eviction.** The cache keeps at most 256 MiB (`MODULE_CACHE_BYTES`). Cranelift's
output for a first-party plugin is 1 to 5 MiB, 2.6 MiB for the SMA plugin above, so that holds
the bundled plugins and some 50 more. After each write, the entries used least recently go until
the folder is under the cap; the entry just written stays, and one larger than the cap isn't
written. A hit sets the entry's modification time to now, which is when it was last used. An
old version of an updated plugin is never read again, so it is the first to go once the folder
fills. Least recently used, rather than oldest first, keeps a plugin that loads on every launch
but hasn't changed in months.

**Installs.** `Host::module_compiler` gives a `ModuleCompiler`, which shares the runtime's engine
and cache and can be sent to another thread. After `PluginFolder::install` installs or updates a
plugin, the app gives the module to it on a worker thread, so the next launch loads it from the
cache and the windows keep drawing while it compiles. The bundled plugins are compiled on the
first launch after an app update, which ADR 0070 gives 2 s.

## Consequences

- On the reference machine, a second launch loaded the SMA plugin in 6.8 ms instead of 404 ms,
  most of it hashing the 9.1 MB `.wasm` and reading the 2.6 MiB entry. #412 measures the start
  with and without the cache.
- `compile_count` on `WasmtimeRuntime`, `ModuleCompiler` and `Host` counts the modules compiled,
  so a test or a profile can tell a launch that compiled its plugins from one that didn't.
- A hit doesn't validate the `.wasm` again. It was validated when it was compiled, and its
  SHA-256 is part of the entry's name and header.
- An app that loses its key, or makes a new one, compiles every plugin once more. On macOS that
  includes the first start of each developer build.
- The cache keeps no record of which plugins are installed, so removing a plugin leaves its entry
  until the cap evicts it.
- A second `unsafe` load, such as `deserialize_file` or a component, needs the same argument and
  goes through `Entry::load` or an ADR of its own.
