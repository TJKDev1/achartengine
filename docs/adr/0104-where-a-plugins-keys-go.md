# 0104: A plugin says where its keys go and what for

- Status: accepted, amended by [ADR 0106](0106-live-orders-are-the-hosts.md) (no plugin signs, so a key
  has no kind, and an exchange's keys belong to the host)
- Date: 2026-12-23
- Issue: #990
- Amends: [ADR 0026](0026-secrets.md) (a call no longer gives the key's form, and the host checks
  the plugin's grant and the saved key), [ADR 0012](0012-plugin-manifest.md) (the `secrets`
  permission's encoding), [ADR 0059](0059-plugin-installs-and-grants.md) (what counts as asking
  for more, and the grants file's lines), and [ADR 0067](0067-sources-list-what-they-can-load.md)
  and [ADR 0075](0075-command-palette.md) (the app offers the entry screen for a refused key)

## Context

The user enters an API key on a trust screen (#234). The screen has to show which servers will get
the key, and whether it is sent to them or only signs requests. A manifest's `secrets` permission
gives only the key's name, so the screen would have to ask the user, who would have to look the
servers up.

The host already refuses to put a secret into a call to a server that the secret wasn't entered for,
and never sends a signing key ([ADR 0026](0026-secrets.md)). Nothing says who chooses those servers,
or what happens when a new version of a plugin, or a second plugin, wants the same key elsewhere.
What the screen shows has to be what the host enforces.

This page says "server" for what a `net` grant and ADR 0026 call a host, and "host" for the program.

## Options

Who says where a key goes:

1. **The user**, who types or picks the servers when they enter the key. It needs nothing from the
   plugin. Most users would copy what the plugin's page tells them, and a wrong pick shows up only
   as a refused request.
2. **The manifest**, for each key, and the user approves it. The screen can show it before the user
   pastes anything, and a change in it can be found.
3. **The plugin at run time**, with a call that asks for a key. The servers could differ on every
   call, so the user would have nothing fixed to approve.

What the host checks when a plugin uses a key:

1. **The plugin's grant.** The app decides the grants of the plugins it bundles without asking the
   user, so an app update could send a saved key to a new server.
2. **One list of servers saved with the key.** Plugins share keys by name, so a server approved for
   one plugin would be open to every other plugin that uses the key.
3. **The grant, and the servers saved with the key for that plugin.** The saved key then holds an
   approval for each plugin, and a server counts only where the user approved it.

## Decision

The manifest says where a key goes (option 2), and the host checks the grant and the saved key's
entry for the plugin (option 3).

**The manifest.** The `secrets` permission becomes `[2, [[name: str, kind: int, servers], ...]]`:

| Kind | Meaning |
|------|---------|
| `0` | A token: sent as it is, or as part of a signed message |
| `1` | A signing key, used as its UTF-8 bytes; never sent |
| `2` | A signing key, used as the bytes its base64 holds; never sent |

`servers` lists 1 to 4 servers, each once, and each must be in the plugin's own `net` permission.
Four fit on the screen beside the field. A plugin that asks for `user-hosts` may write nil instead,
for any of its keys. Nil stands for the servers the user typed for `user-hosts`, at most 4 of them,
and never for the manifest's own. `StaticManifest::check` stops a plugin that breaks these rules
from compiling, and the decoder refuses it.

A server is written as a `net` grant names it, and compared byte for byte: in lower case, with a
port only where it isn't the default, and without a dot at the end.

The Sign use of a call loses its `key form`, since the manifest gives it and the two could disagree.
The entry screen can then refuse a base64 key that doesn't decode before it is saved.

**The grant.** `Permission::Secrets` holds the same list, both in the manifest and in what the user
approved. For each key, `Grants::new` keeps the servers that are in both, and grants nothing if the
kind differs ([ADR 0020](0020-grants-and-typed-refusals.md)). Where the manifest has nil, the
approval holds the servers the user typed, written out under the key.

A grants file has a line for each key. The kinds are `token`, `signs-text` and `signs-base64`, and
`*` stands for nil, which only an `asked` line may have. The `secret` lines of a list make one
`secrets` permission, and two lines for one key are damaged. The servers the user typed get a line
of their own, since they can't be told apart once they have joined the `net` line:

```
asked secret x-key token api.x.com stream.x.com
asked secret x-secret signs-base64 *
approved user-hosts hooks.example.com
approved secret x-key token api.x.com stream.x.com
approved secret x-secret signs-base64 hooks.example.com
```

**The saved key.** The operating system's store holds one item for each key, with its value, its
kind and an entry for each plugin that may use it. An entry holds the kind and the servers the user
approved for that plugin, and whether the plugin was bundled, installed or linked by a developer
tool, since a plugin of another origin can have the same id. The entries are there and not in a file
so that editing the grants file alone can't add a server.

In a signed macOS app with the hardened runtime, other programs can't read the item, though they can
replace it (#988). In other macOS builds and on Windows, other programs of the same user can read
and change it (ADR 0071). Linux has no store yet.

If the store is missing, locked or refuses, the key isn't saved, and the screen says so. The host
never writes a key to a file, and no setting makes it.

**The check.** A call may use a key only if all of these hold:

- the plugin's grant lists the call's server for the key;
- the saved key has an entry for the plugin, of the plugin's origin, that lists it too;
- the grant, the entry, the saved key and the call agree on the kind.

A key that isn't saved is Failed, as in ADR 0026, and any other mismatch is Denied. The host records
which key, server and kind it refused, for every instance of a plugin and for a key that isn't saved
too. The app offers the entry screen whenever such a refusal is on record, whatever the plugin
answered, and for bundled plugins as well. A redirect is a new request, so it is checked again
(ADR 0022).

**Getting an entry.** A plugin gets its entry when the user approves it on the entry screen or in a
prompt, each of which shows the plugin and its servers. On the entry screen that happens when they
save the key, or for a key that is already saved, without entering it again. Until then the plugin
can't use the key, even if it is bundled and its grant allows it. When a plugin asks for a key that
is already saved, the prompt says that it is, which plugins use it, and which of the servers are new
to this plugin.

A prompt that a developer tool opened ([ADR 0074](0074-developer-control-channel.md)) can't give an
entry. A signed request can place a real order, so the user does that on the entry screen.

**Asking for more.** A plugin also asks for more when its manifest adds a server to a key, changes
a list to nil or back, or changes a key's kind. As with any other permission, it keeps its old
grants until the user reviews the new ones. A key with a new server goes on working for the old
ones. A key whose kind changed doesn't work until then, because its old grant no longer fits.

A bundled plugin has no review. When an app update adds a server to one of its keys, the host
refuses the key there until the user approves it on the entry screen.

**One kind for a name.** Plugins that share a key must agree on its kind. If a plugin declares
another kind for a saved key, the entry screen names the plugins that use the key and says they stop
working if it is replaced. Replacing it with a key of another kind removes their entries. Replacing
it with one of the same kind keeps them, and the screen lists every plugin with its servers.

**Taking an entry away.** A plugin loses its entry when it is removed or unlinked, and when the user
refuses the key in a review or takes the plugin off it on the entry screen. Installing a version
cuts the `asked` and `approved` lines and the entry to what its manifest lists, so a server that
comes back later has to be approved again. For a bundled plugin the host cuts the entry when it
loads the plugin.

Entries can be left over, for example when the store was locked or someone deleted the plugin's
folder by hand. So before the host installs or links a plugin whose id has no install, it removes
any entry under that id, and stops if the store refuses.

When an entry gets smaller or a key is removed or replaced by one of another kind, the host restarts
everything that runs the plugin: its nodes, catalog, palette instance and quotes. That closes the
connections they opened with the key. `Host::set_approval` does the same for grants
([ADR 0079](0079-changing-a-loaded-plugins-grants.md)), but not when they stay equal.

**The order of writes.** To give a plugin more, the host writes the store first, then the module and
the grants. To take something away, it writes the grants first. A change that does both writes the
store with the old and the new servers, then the module and the grants, then the store with only the
new ones. If the first write to the store fails, nothing is installed or changed, and the prompt
says why. If a later write fails, the host puts the old entry back. If that fails too, the wider
entry allows nothing new, since the grant still lacks the server.

## Consequences

The entry screen and the prompt show what the host enforces, and neither asks the user for a server.

The host decides where it puts a key, and can't decide what a server does with it. A server that
repeats a request can show the plugin a token or a signature, and the plugin could then send that to
any server in its `net` permission. The screens therefore say "Sent to" and "Only signs", and the
prompt may no longer say that a plugin never sees the keys, which is true only of signing keys.

A plugin can list a server of its own beside the exchange's. The screen shows every server in full
with equal weight, but only the user can spot one that doesn't belong.

A plugin is known only by its id until packages are signed (#130). A module installed over another
with the same id gets its keys at the servers already approved, so installing over a plugin that has
entries always shows the prompt, even if the new version asks for nothing more.

The user can't add a server that the plugin didn't declare. When an exchange gets a new address, its
plugin needs a new version, unless it asks for `user-hosts`.

A key shared by several plugins has to be approved for each of them, where a grant for its name was
enough before.

Every plugin that uses `secrets` must change its manifest and be rebuilt; in the engine that is one
test plugin. `ABI_VERSION` stays 11, which still gathers layout changes before the ABI is published
(DESIGN §6.5). A grants file with the old `secrets` line counts as damaged, so its plugin must be
installed again. No saved key is lost, because the desktop host has had nowhere to keep one.
