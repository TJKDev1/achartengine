# 0096: A save is one rename, and `workspace.json` names the folder of its stores

- Status: accepted
- Date: 2026-12-22
- Issue: #246
- Amends: [ADR 0010](0010-workspace-folder.md), [ADR 0055](0055-desktop-workspaces-and-node-links.md),
  [ADR 0066](0066-windows-in-workspace-json.md)

## Context

`Host::save_workspace` wrote each file beside the one it replaced, then renamed them one by one,
`workspace.json` last. A crash between two renames, or a rename Windows refused because another
program held the file open, left new stores beside the old `workspace.json`. The old workspace
then opened with another workspace's stores.

A plugin's store is also written outside a save. Each `set` replaces the store file at once
([ADR 0021](0021-storage-host-calls.md)), so while the app runs from a workspace's folder, the
stores there are already the newest ones, and ADR 0055's save copied every one of them onto
itself.

## Options

1. **A stores folder for each save.** `workspace.json` names the folder, and the rename of that
   file switches both. If every save makes a folder, every save copies every store.
2. **A new folder only for stores from elsewhere.** As option 1, but a save into the folder the
   session's stores are already in keeps that folder, and is the rename of `workspace.json`
   alone.
3. **A folder for the whole workspace per save**, with a file that names the current one. People
   and tools could no longer read `workspace.json` in a fixed place.
4. **A journal of the renames** that the next open finishes or undoes. Recovery code would run
   only after a crash, and an open would have to write.
5. **Stores inside `workspace.json`.** One file, but a store may be megabytes of bytes, and every
   save would write them all as text.

## Decision

Option 2.

**The name.** Format version 9 adds a `stores` member: `"plugins"` or `"stores-<number>"`
(`StoresFolder`). No other name reads, so a workspace from elsewhere can't point the host outside
its folder. Files of versions 1 to 8 mean `plugins`.

```text
my-workspace/
  workspace.json     names the folder below
  plugins/<id>/      each plugin's store, or stores-<number>/<id>/
  journals/          sessions' journals, once #244 adds them
  .workspace.lock    held during a save
```

**A save into the folder the stores are in** syncs the folders of the stores that changed, writes
`workspace.json.partial`, renames it and copies nothing. What a plugin stored since the last save
stays even if the save fails: that is the promise of `set`, and it holds for either version of
`workspace.json`, since both name the same live stores.

**A save from elsewhere**, such as a save-as or the first save of a workspace that replaces a
damaged one, copies the stores into a new `stores-<number>` folder, then renames. The number is
above that of every such folder there and of every one that `workspace.json` or a migration backup
names, so an old file never comes to name another workspace's stores. The save never uses
`plugins`, even if that is missing. A file from before version 9 means that folder and would open
with the new stores after a crash, and a process with a new, unsaved workspace there keeps its
stores in it before the folder exists. If the save fails, it deletes its copy.

**Older workspaces** open as they are. Their first save writes version 9 with `"plugins"` and
leaves the stores in place, so nothing is copied or moved that a crash could lose.

**Older apps** refuse version 9 as `WorkspaceError::Newer`, and the AChart app then leaves the
folder alone. Without a new version they would skip the member and open the workspace with the
stores in `plugins`, or none. No app release has written version 8, but development builds have,
and ADR 0066 lets a member join a version only if an older engine may skip it.

**What reaches the disk, in order.** Before the rename: each new or changed store's bytes and its
plugin's folder, the stores folder, the bytes of the new `workspace.json` and of a migration
backup, and the workspace's folder. After it: the workspace's folder again, and only then may
old stores be deleted. On macOS and Linux these are `sync_all` calls on the files and folders,
which on macOS also flush the drive's cache. Windows has no documented call for a folder's names.
There the files are synced, and NTFS journals changes to names in order, so a power cut can undo
the latest ones but can't keep the deletion of the old stores without the rename before it. A file
system that can't sync a folder gives the same guarantee only if it keeps that order.

**Who may delete.** Every save, once its rename is on disk, deletes the stores folders in the
workspace that `workspace.json` doesn't name: the replaced workspace's and those of crashed saves.
Locks keep it from deleting stores in use. A process holds a shared lock on the file `in use` in
its stores folder from the open, or from the first use of a store in a new workspace. The save
deletes a folder only if it can lock that file alone. `.workspace.lock` is held by one save at a
time, and shared by a process while it finds or claims its stores, so no save deletes them in
between. The system drops the locks of a process that ends. A process that may only read a lock
file still locks it, but it can't make one, so its stores can go from a folder that no version 9
save has written to. Where the save can't lock, as on some network shares, it deletes nothing.

**Names that nodes claim** ([ADR 0021](0021-storage-host-calls.md)) have a file each in the stores
folder, `claim <plugin id> <the name in hex>`, which the process locks alone while one of its nodes
holds the name. Like `in use`, the file stays when nobody holds it. A process that changes a store
locks the file `write <plugin id>` for as long as that takes. A save that deletes the folder
deletes these files with it. After a save-as, the session's nodes hold their names in the new
folder and no longer in the old one. The two are separate accounts from then on, and a process can
open each.

**Stores that go anyway.** Someone can still delete or move a folder in use, by hand or where it
can't be locked. The host remembers which plugins had a store, and on macOS and Linux the
folder's device and inode. Windows moves no folder that holds an open file. If a store is gone or
another folder is in the place of its own, the save copies its stores to a new folder, as a save
from elsewhere does, taking what it had read from memory. `Host::lost_stores` names the plugins
whose stores were gone unread. The folder they were in may still hold them, as when
a disk is mounted again, so this run of the app never deletes it. If the copy fails, the save leaves the stores where they are and
reports the ones that are gone. It never refuses because of them, since that would lose the graph
too. Until the next save, a plugin's calls that need such a store or folder fail, so that an empty
store doesn't replace one that comes back.

If the sync after the rename fails, the save has succeeded, but a power cut could still bring the
old file back, so its stores stay until the next save.

A save deletes only files named `store`, or `store.partial` with or without a word after it, in a
folder named after a plugin id, that begin as a store does. Each process writes a partial file of
its own name, since where nothing can be locked two may write one store at once. The next process
that locks the store deletes the ones a crash left. A save follows no links. A folder goes only when
it is empty, so a file someone else put there stays, and so does its folder. An app that has to know
whether a folder holds only stores, as before it takes a `plugins` folder for its own, asks
`holds_only_stores`, which goes by the same rule.

**Two processes on one workspace** still overwrite each other's `workspace.json`. If both use the
same stores folder, a write to a store keeps what the other wrote to other keys (ADR 0021), and
nodes that must not share a key claim it. An older build of the app doesn't do this: it writes its
old copy of a whole store back. A process whose workspace was replaced keeps its stores,
and its next save brings its whole workspace back.

**The rest of the folder.** Journals (#244) hold their own steps and will be appended to outside a
save, so a save doesn't touch `journals/`. A migration backup
([ADR 0062](0062-layered-settings-presets-and-sharing.md)) is written beside its place and renamed,
since half a backup made each later save fail. The backup names the stores folder in use when it was made, which
stays until a save from elsewhere replaces the workspace. `Host::workspace_summary` reads `workspace.json` alone. Setup
and share folders hold no stores.

## Consequences

- An autosave costs `workspace.json` and the sync of the stores that changed. A save from
  elsewhere takes the size of all stores, twice on disk until the old ones are deleted.
- `workspace.json` copied without its folder opens, and `Opened::missing_stores` names the
  stores folder that isn't there.
- An app must not assume that stores are in `plugins`. A new workspace's `FileStorage` starts
  there, as before.
- A `stores-<number>` folder without a `workspace.json` looks like a crashed first save. Someone
  who deletes only `workspace.json` loses those stores at the next save into the folder.
- Opening makes two empty lock files. A process of an older app holds none, so a newer app that
  saves another workspace over its folder deletes its stores, as every save did before.
- An open, a save or the first use of a store in a new workspace waits while another process
  saves into the folder.
- Each file operation of a save goes through `Disk`, where tests stop it before every step.
