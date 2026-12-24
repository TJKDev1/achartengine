# 0021: Storage host calls, and how a plugin gets the results of I/O

- Status: accepted
- Date: 2026-12-02
- Issue: #164

## Context

The `storage` permission gives a plugin a private key-value store (DESIGN §8), kept in the
workspace's `plugins/<id>/` folder ([ADR 0010](0010-workspace-folder.md)). Storage is the first
host call that needs I/O, so it's the first to answer Pending and deliver its result in a
later Update ([ADR 0014](0014-host-calls.md)). Three things weren't settled: how `achart-host`
hands the I/O to the app, how the result travels from the host's services to the node's next
Update, and how a plugin reads the result without async.

The desktop app can write files at once, but a browser's IndexedDB only answers later, so the
host can't assume the I/O is done when the call returns.

## Options

How the host hands storage to the app:

1. **A backend trait.** `achart-host` defines `StorageBackend`, the app implements it, and the
   backend reports each call's end through a handle it got with the call, at once or later.
2. **A queue the app drains.** The services queue each call in a shared handle, as `Logs` does,
   and the app reads them, does the I/O and hands back the results. Less engine code, but every
   app writes the same loop and must match results to calls itself.

How a plugin gets a result:

1. **It polls a token.** Each I/O function returns a `Token<T>`, the node keeps it, and calls
   `take` in each update until it returns the result. The node stays a plain `Node`, and a
   `Recomputed` node can use storage too.
2. **A handler**, as ADR 0014 sketched: an SDK trait with a method the SDK calls for each
   result before `update`. Another trait to implement, and its results arrive untyped unless
   the trait is generic per call.

## Decision

Option 1 for both: a backend trait in the host, and a token the node polls.

The calls, and the types of their results, which `achart-abi`'s `CallValue` encodes into a call
result's `bin`:

| Call | Encoding | Result |
|------|----------|--------|
| Get | `[1, key: str]` | `Option<Vec<u8>>`: `nil`, or the value as a `bin` |
| Set | `[2, key: str, value: bin]` | `()`: `nil` |
| Delete | `[3, key: str]` | `()`: `nil` |
| Keys | `[4]` | `Vec<String>`: `[str, ...]`, in byte order |
| Forget | `[5, id]` | none: the host answers Done |
| Claim | `[42, name: str]` | `bool`: whether the node holds the name |

New calls don't change the other layouts, so none of them raises `ABI_VERSION`.

**In the host.** `HostServices` refuses a storage call with Denied unless the grants allow
`storage`, with Malformed if the key is empty, and with Too large if it is longer than
`MAX_STORAGE_KEY_BYTES` (256), so a backend can keep keys in columns of a fixed size. Any other
string is a key, `/`, `..` and NUL included, so a backend that keeps values in files encodes
each key rather than use it as a file name. Then it numbers the call, hands the app's `StorageBackend` a `StorageCall` with the plugin's id, and answers
Pending with the number. Services without a backend, or whose backend the app is borrowing,
fail the call with Failed.

Each `StorageCall` carries a `Completion<T>` of its result type, so a backend can't answer a get
with a list of keys. Finishing it queues the result in the node's `NodeLink`, and dropping it
unfinished queues a Failed result, so a plugin never waits for a result that won't come. The
backend must run one plugin's calls in the order they started, and keep each store within a
quota, failing a set that would pass it with Too large. `MemoryStorage` is a backend that keeps
the stores in memory and finishes each call at once. Tests use it, and so can an app with
nowhere to save.

**The link.** `NodeLink` is what the services and the node share. It replaces the
`ReadLicence` handle of ADR 0016 and also holds the results that wait for the node. The app
gets it from `HostServices::link` and gives it to `PluginNode::new`. Each Update takes the
waiting results with it. A result arrives during a step or between steps, so after each step,
and each time its backend finishes calls, the app wakes every node whose link `has_results`.

**Claims (#1118).** A plugin's nodes share its store, also with those of another process that has
the workspace open. Two nodes with one paper account would overwrite each other's orders. So a node
can claim a name in its plugin's store, and the store itself checks nothing: what a name stands for
is an agreement between the plugin's own nodes. No other plugin sees it.

- One node holds a name at a time. A claim of a name that another holds gets `false`, and the node
  claims it again later if it still wants it, in an update that something else caused. The host
  doesn't say when a name is free.
- The node holds the name until it is removed, its plugin is unloaded or the process ends. A node
  that failed keeps it, so that no other node takes an account that is about to come back. The
  claims it made in the update that failed fail too, and once it updates well again it can claim as
  before.
- A node that is built anew, as after a change of its settings, keeps a name that its new instance
  claims by the end of its first Update that doesn't fail, and loses the others. So a plugin claims
  in Init. The host can't keep a name for longer: it doesn't know which setting named the account.
- An edit that the graph refuses takes no name, since the app answers claims only for nodes in the
  graph. It does so before and after each step, with `Claims::settle` in `achart-host`.
- A name is 1 to 64 bytes (`MAX_CLAIM_BYTES`). A plugin's nodes hold at most 16
  (`MAX_CLAIMS_PER_PLUGIN`) and those of all plugins 64 (`MAX_CLAIMS`). A claim past that is Too
  large. Each name keeps a file open, and macOS lets an app that was started from the Finder open
  256 files in all, sockets included.
- A node reads only after `true`. By then everything the last holder set without an error is in the
  store, as the host runs a plugin's calls in order.
- Without the `storage` permission the call is Denied, and so it is from a catalog, a palette or a
  quotes instance, which are no nodes of the graph. In an app that answers no claims it is Failed.

Between processes the desktop host locks a file per name, which the system frees when a process
ends ([ADR 0096](0096-one-rename-per-save.md)). If it can't be locked, as on some network shares,
the claim fails and never says `true`. A save-as is the exception. Its nodes were told that they
hold their names, so in a new folder that can't be locked they go on holding them without a lock.
No other process gets `true` there either. If only a passing error kept the lock away, such as too
many open files, the host tries for it again at later steps. Until it has the lock, another process
that opens the copy could get the name, and the plugin's log says so. If one did, the node loses the
name, its next claim gets `false`, and the log says that too.

**Several processes, one store.** Each process keeps a store in memory and writes the file whole,
so one with an old copy would overwrite what another wrote, the holder's account too. So in the
desktop host a set or delete first locks the plugin's store against other writers and reads the file
again. Taking a name reads the file again too. A get can answer with what another process has since
replaced.

- A write that finds the store locked waits. All the writes of one step wait for at most 50 ms
  together, since the window stands still meanwhile, and from then on such a write fails at once
  until the next step. The plugin gets the error as Failed and has to write again. Another plugin's
  writes don't hold it up, as each store has a lock of its own.
- Once the stores folder is marked as in use, a write doesn't wait for a save. That happens when a
  workspace opens. In a new workspace the first write marks the folder, and if another process saves
  there at that moment, the frame waits until that save is done.
- Where nothing can be locked, a write still reads the file first, but another process may write in
  between. An error that passes, such as too many open files, fails the write instead.
- An older build of the app neither locks nor reads again. Beside a newer one it writes its old copy
  of the whole file back.
- A store file that no longer reads back is replaced at the next write by a process that had read it
  whole, with a line in the plugin's log. Any other process fails the call and leaves the file. A
  claim of a free name fails while the file is damaged, since the store in memory may be from before
  the last holder's writes.
- A store file in a newer format isn't damaged. Every call on it fails, and it stays.

**Journaling.** A plugin node is journaled if its grants hold any permission: each one reaches
outside the graph, so running the node again in a replay wouldn't give the same answers, and
its side effects mustn't happen twice. The link carries this to the node, which the graph reads
when the node is added.

**In the SDK.** `achart_sdk::host::storage` has `get`, `set`, `delete`, `keys` and `claim`. Each
returns a `Token<T>`, or the `HostError` the host refused the call with. The SDK keeps the results
an Update brings, before the node updates, and `Token::take` returns the result once it's there.
Dropping a token sends Forget with its id, and the host throws the result away, whether it has
arrived or not, so the result never wakes the node. A plugin that doesn't care about a set's result
drops the token at once. Without Forget, the app would wake the node for a result nobody waits for,
and a plugin that writes in each update would wake itself forever. If the host can't be told, as
natively, the SDK throws the result away when it arrives. An Update with a result for a call that
isn't waiting fails, since that host breaks the ABI. Natively there's no host, and the calls fail
with Failed.

## Consequences

A plugin caches what it computed, or keeps a user's choices, with one call and one token. The
app implements one trait per platform, and the desktop backend puts the stores under the
workspace folder.

A value is at most what fits in a 64 KiB host call. A plugin that stores more splits it across
keys. The quota is the backend's to set, so the app chooses it.

The app must wake nodes whose results wait. A node that it never wakes never sees them, though
they stay in its link.

A plugin's native tests can't use storage, as they can't see what it logs (ADR 0014). The wasmtime
harness runs a plugin in a `TestHost` with a `MemoryStorage`, and its `plugin_node_in` returns the
node's link, so a test drives the node as an app would. `TestHost::settle_claims` answers claims,
and `claimed_elsewhere` holds the names of another process.

## Open questions

- **Native storage.** Natively the calls fail. Options: leave it; or let `ComputePlugin` keep a
  store in memory and deliver the results with the next Update it answers. Proposed: the store
  in `ComputePlugin`, once a plugin's native tests need it.
- **Bigger values.** Options: keep the 64 KiB call limit; or let a set stream a value in parts.
  Proposed: keep it until a plugin needs more, which the files area of `plugins/<id>/` may
  answer instead.
