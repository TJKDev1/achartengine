# 0079: Changing a loaded plugin's grants

- Status: accepted, amended by #261 (a reload restarts the plugin's nodes the same way)
- Date: 2026-12-19
- Issue: #364

## Context

[ADR 0059](0059-plugin-installs-and-grants.md) keeps the user's approval of each plugin and lets
them review it in the plugin manager, and the app's source picker offers the same review when a
catalog answers `Denied` ([ADR 0067](0067-sources-list-what-they-can-load.md)). The desktop host
read the approval once, in `Host::load_plugin`, so a review took effect at the next start: the
picker showed "Restart to apply", and a catalog that the user had just granted a server kept
answering `Denied` (achart-app #57). A revoked permission kept working until the next start too.

Each node and catalog runs on its own instance, whose `HostServices` holds a copy of the
plugin's `Grants` from when it started ([ADR 0020](0020-grants-and-typed-refusals.md)). Its
`NodeLink` also records what follows from them: whether the node is journaled, its orders grant
and whether it reaches the network. Requests it sent to the network run on worker threads
([ADR 0072](0072-desktop-network-backends.md)), and a response reaches the instance through the
inbox its pending call holds.

## Options

How a running plugin gets its new grants:

1. **Build its instances again.** The host stores the new approval, builds the plugin's nodes
   again from their descriptions with `Graph::restart`, and restarts its open catalog with the
   settings it opened with. Every new instance starts with the new grants and a link that
   follows from them, and the old instances go with their connections and event streams.
2. **Share one `Grants` between the plugin's instances and change it in place.** Narrowing
   would hold without a restart, so a source would keep its data. But the link's flags would
   still follow from the old grants, an open connection to a revoked host would need closing
   by hand, a widened grant would still need a restart where it changes the link, and
   `achart-host` would need a shared, mutable grants type that every call reads.

Where the restart goes in the history:

1. **One undo step, labelled `Restart` and the plugin's name**, made of the restarts as
   `Host::restart` and a hot reload already make them. Undoing it builds the nodes again with
   the grants they have then, and puts back a node the step removed.
2. **Outside the history.** The graph keeps edits out of the history only in a repair, which is
   for load time ([ADR 0045](0045-undo-history-across-reload-and-replay.md)), and a replay has
   to restart the same nodes at the same step, so this needs a new kind of edit in the core.

What happens to a node of the plugin that doesn't start again, such as one whose Init needs a
permission the user took away:

1. **Remove it in the same undo step**, and report it, so no node runs on with the old grants.
2. **Leave the old instance running.** The revoked permission would keep working.

## Decision

Option 1 in each case.

`Host::set_approval(plugin, approved)` stores what the user approved and compares the grants it
gives with the old ones. If they're equal, nothing restarts. Otherwise the host restarts the
plugin's nodes in one undo group: those no other node of the plugin feeds first, each with
`Graph::restart`, which builds the nodes downstream too, so a chain of the plugin's nodes starts
again once. A restart fails as a whole and names the node that didn't build. If that node is
the plugin's, the host removes it in the same group and tries the restart again without it, so
a source stays when only a filter of the plugin below it fails. If it is another plugin's, the
host leaves it and removes the plugin's node it restarted from instead. Then the host restarts the
plugin's catalog if it is open. `Regranted` lists the nodes restarted, those removed and why,
and whether the catalog restarted. A narrowed grant then holds from the plugin's next host call,
since no old instance runs again.

The approval is what the app saved with `PluginFolder::set_approval` after the user's review, so
a widened grant is one the user has just allowed. `Grants::new` still bounds it by the manifest,
so an approval can't grant what the plugin didn't ask for.

`Host::restart_catalog(plugin)` closes an open catalog and opens it with the settings it opened
with and the plugin's grants now. The open catalog keeps its resolved settings for this. The
app calls it through `set_approval`, or alone, and then asks the new catalog for the query's
first page, since a cursor of the old one may not hold for the new one.

**Calls in flight.** The old instance's requests to the network keep running on their worker
threads. Each holds the inbox of the call it answers, and no instance reads that inbox once the
old one is gone, so a response that arrives after the revoke reaches no plugin. The service
requests the old instance held, such as the app's page requests to a catalog, fail when nothing
holds that inbox any more: at once for a catalog with no network request in flight, and
otherwise once the last of them finishes. The app asks the new catalog again without waiting
for them.

## Consequences

- The picker and the plugin manager apply a review at once: the app saves the approval, calls
  `Host::set_approval`, and asks a restarted catalog for the first page again. "Restart to
  apply" goes away.
- A grants change restarts the plugin's nodes, so a source loads its data again, and the nodes
  downstream reset. It is one undo step, which clears the steps to redo as any edit does.
  Undoing it doesn't change the grants back.
- An undo that puts back a node the restart removed builds it with the grants it has then, and
  fails the same way if they haven't changed.
- A request to a revoked host that was in flight still finishes on its worker thread and counts
  against the plugin's share of the pool until then ([ADR 0072](0072-desktop-network-backends.md)).
- Reloading a plugin from a new module while the host runs uses the same restart, in a step
  labelled `Reload` and the plugin's name (ADR 0074's amendment for reloads, #261).
