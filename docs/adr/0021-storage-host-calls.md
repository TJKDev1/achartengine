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

New calls don't change the other layouts, so `ABI_VERSION` stays 7.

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

**Journaling.** A plugin node is journaled if its grants hold any permission: each one reaches
outside the graph, so running the node again in a replay wouldn't give the same answers, and
its side effects mustn't happen twice. The link carries this to the node, which the graph reads
when the node is added.

**In the SDK.** `achart_sdk::host::storage` has `get`, `set`, `delete` and `keys`. Each returns a
`Token<T>`, or the `HostError` the host refused the call with. The SDK keeps the results an
Update brings, before the node updates, and `Token::take` returns the result once it's there.
Dropping a token sends Forget with its id, and the host throws the result away, whether it has
arrived or not, so the result never wakes the node. A plugin that doesn't care about a set's
result drops the token at once. Without Forget, the app would wake the node for a result nobody
waits for, and a plugin that writes in each update would wake itself forever. If the host can't
be told, as natively, the SDK throws the result away when it arrives. An Update with a result for a call that isn't waiting fails, since
that host breaks the ABI. Natively there's no host, and the calls fail with Failed.

## Consequences

A plugin caches what it computed, or keeps a user's choices, with one call and one token. The
app implements one trait per platform, and the desktop backend puts the stores under the
workspace folder.

A value is at most what fits in a 64 KiB host call. A plugin that stores more splits it across
keys. The quota is the backend's to set, so the app chooses it.

The app must wake nodes whose results wait. A node that it never wakes never sees them, though
they stay in its link.

A plugin's native tests can't use storage, as they can't see what it logs (ADR 0014). The
wasmtime harness runs a plugin in a `TestHost` with a `MemoryStorage`, and its `plugin_node_in`
returns the node's link, so a test drives the node as an app would.

## Open questions

- **Native storage.** Natively the calls fail. Options: leave it; or let `ComputePlugin` keep a
  store in memory and deliver the results with the next Update it answers. Proposed: the store
  in `ComputePlugin`, once a plugin's native tests need it.
- **Bigger values.** Options: keep the 64 KiB call limit; or let a set stream a value in parts.
  Proposed: keep it until a plugin needs more, which the files area of `plugins/<id>/` may
  answer instead.
