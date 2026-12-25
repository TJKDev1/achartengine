# 0074: A local control channel for developer tools

- Status: accepted
- Date: 2026-12-14
- Issue: #260
- Work:
  - #513 moves the JSON code into `achart-json`, and #514 adds a compact writer
  - #515 builds `achart-dev-channel`
  - #516 builds the server in `achart-desktop`, and #517 its instance lock
  - #518 unloads a plugin from a running host
  - #519 compiles loads and reloads off the event loop
  - #520 marks who started an invocation
  - #521 changes the permission prompt for a developer tool's install
  - #522 tests the rules in "What the channel never does"
  - #523 writes the protocol's reference page
  - #412 profiles the host with the channel open
  - #261 to #264 add the operations in the table below that need them
- Amends: [ADR 0035](0035-workspace-json.md) (its JSON reader and writer move to a crate of their
  own), [ADR 0052](0052-commands-and-shared-topics.md) (an invocation says who started it),
  [ADR 0059](0059-plugin-installs-and-grants.md) (a channel install opens a labelled prompt) and
  [ADR 0064](0064-shell-role.md) (the title bar shows a `Dev` mark while the channel is open, and
  no shell host call acts during a command the channel runs), and by the amendment for reloads,
  [ADR 0034](0034-node-usage-and-hot-reload.md) (the desktop host keeps a plugin's id as its
  nodes' kind across a reload, and watches the plugin's file)

## Context

achart-app's developer mode (achart-app#9) gives plugin authors an `achart dev` command line. A
person in a terminal, a script and a coding agent such as Claude Code or Codex run the same commands
and can ask for JSON answers. With it they load a plugin into the app they have open, reload it
after a build, read its logs and timings, inspect the graph, record a node to replay in a test, and
look at a chart as a PNG. Every one of those needs a way into a running `achart-desktop` host from
another process on the same computer. The engine has none.

Any app on the engine that offers dev tools needs the same way in, so by the rule of
[ADR 0023](0023-open-app-and-desktop-host.md) the channel and its operations belong in the
engine, and the toggle, panels and command line that use them belong in the app.

The user approves a plugin's permissions on a trust screen
([ADR 0059](0059-plugin-installs-and-grants.md)), arms a live broker by hand
([ADR 0031](0031-order-ports-and-arming.md)), enters keys that plugins never see
([ADR 0026](0026-secrets.md)), and recognises the host's screens by a trust mark that plugins
can't read ([achart-app VISION §3][vision]).
The channel must not become a way around any of these. It must also treat every broker plugin
alike, so it can't favour brokers the app has programs with
([achart-app NEUTRALITY][neutrality] rules 2 and 5),
and it must cost nothing while dev tools are off, against the budgets of
[ADR 0070](0070-performance-budgets.md).

The channel can't defend against a process running as the user: any such process can already rewrite
a plugin's grants file, replace its module or read the preferences, because the operating system
protects files per user, not per program. The channel promises that nothing from another user or
another computer reaches it, and that its own operations never do what the trust screens exist for.
A coding agent given the `achart dev` command line, and nothing else, can't use it to approve a
plugin, see a secret or send an order.

The host already has most of what the commands read: `Graph::descriptions`, each node's `Logs` and
`Meter` ([ADR 0034](0034-node-usage-and-hot-reload.md)), `reload`, `PluginFolder`, the bus's
commands ([ADR 0052](0052-commands-and-shared-topics.md)) and the output hash a replay compares
(DESIGN §7). The engine has no serialization library: `achart-workspace` writes its JSON by hand
(ADR 0035).

## Options

How a client reaches the host:

1. **A local socket**: a Unix domain socket on macOS and Linux, a named pipe on Windows. Only
   processes on this computer can open either, and the operating system checks who may, by the
   socket's folder permissions or the pipe's access list.
2. **HTTP or a plain socket on localhost TCP.** Every language can call it, but every process on
   the computer, of any user, can connect, and so can a web page in the user's browser through
   DNS rebinding unless each request checks `Host` and `Origin`. The port still has to be found
   through a file, Windows and macOS firewalls may ask about a listening app, and one wrong bind
   address puts the channel on the network.
3. **stdio, with the CLI starting the host.** No listener at all, but the CLI would own a second
   app process with its own windows. The user usually has the app open already, and dev mode
   exists to steer that one.
4. **An MCP server inside the host.** Agents could call it directly, but the engine would carry
   one agent protocol's versions and transport, and people would still need a CLI. achart-app#9
   already decided that an MCP server, if agents need one, wraps the CLI.

The message format:

1. **JSON, one message per line.** Readable in a terminal, and the JSON the CLI prints is the
   host's answer as it is.
2. **MessagePack**, as the plugin ABI uses. The CLI would decode and re-encode every answer for
   people and agents, and debugging the channel would need a tool.
3. **HTTP framing over the local socket.** It would bring an HTTP parser for request and answer
   pairs that a line already frames.

Who may connect:

1. **The operating system's checks, the peer's user and a token**: a socket folder only the user
   can open, or a pipe whose access list names only the user; on each connection, the user the
   other end runs as; and a random token from a file only the user can read, sent first.
2. **The operating system's checks alone.** One mistake in a folder's mode or a pipe's access
   list would open the channel to other users with nothing behind it.
3. **The operating system's checks and a token, without the peer's user.** The peer check needs
   `libc` on Unix, but so does checking the folder's owner, which every option needs, so leaving
   the peer check out saves nothing.

Which plugins a client may load, reload and unload:

1. **Only plugins the channel linked**, installed in a dev folder of their own, apart from the
   user's installs. A client can't touch a plugin the user installed.
2. **Any plugin, with a prompt whenever a module is replaced.** A client could still replace an
   installed broker's code, and the user would see a prompt for a plugin they already trust.
3. **Any plugin whose manifest asks for no `orders` or `secrets`.** A plugin granted `net` alone
   could still have its code swapped to send what it reads elsewhere.

## Decision

A local socket, JSON lines, all three checks on who connects, and only plugins the channel linked:
option 1 in each case. The channel is off unless the app opens it, and the app opens it only in
developer mode.

### Where the code goes

A new crate, `achart-dev-channel`, holds what both ends share: the message types, reading the
discovery file, and a blocking client that finds the host, checks it is the user's, says hello and
sends requests. It is native only and depends on `achart-json`, so the app's command line links it
without wasmtime, wgpu or winit. `achart-desktop` depends on it and holds the server: the listener,
the token, the operations and the `Dev` mark.

`achart-json` is `achart-workspace`'s JSON value tree, parser and writer moved into a `no_std` crate
of their own, so the workspace and the channel share one JSON implementation and the engine still
has no serialization library. The move makes its items public API, with a `public-api.txt`, and it
gains a compact writer that puts a value on one line, since the workspace writer indents. The
channel depending on `achart-workspace` for its JSON would have linked a workspace format into every
client.

The app keeps the rest: the developer mode setting and where it is saved, the folders it passes to
the host, the `achart dev` command line with its arguments and its output for people, the dev
panels, and the docs page that agents read. The dev panels run inside the app and read the host's
API directly; the channel is for other processes. `achart dev <folder>`, which starts the app with
developer mode on for that run (achart-app#9), counts as the app opening the channel in developer
mode. A coding agent may start the app this way too; the `Dev` mark shows, and the rules below hold
whoever started it.

### Opening and finding the channel

`Host::open_dev_channel(folder, socket_folder)` opens the channel and returns a handle; dropping the
handle closes it. The app passes a folder of its own, such as `dev` in its data folder, and
optionally a shorter folder for the socket (below). Like the plugin folder (ADR 0059), the host
reads no environment variable or platform folder. While the channel is open the folder holds:

```text
dev/
  channel.lock   held locked while the channel is open
  channel.json   how to connect: written after the socket opens, removed before it closes
  channel.sock   the socket, on macOS and Linux
  plugins/       the plugins the channel linked, one folder each, as ADR 0059's plugin folder
  stores/        what those plugins' nodes store, one folder each
  catalogs/      what their catalogs and quotes store
  out/           PNG renders and recordings the host writes for clients
```

The host first takes an exclusive lock on `channel.lock` with `File::try_lock`, which is `flock` on
Unix and `LockFileEx` on Windows, and holds it while the channel is open. If another instance holds
it, opening fails with `AlreadyOpen`. The operating system drops the lock when a process ends, so a
crash never leaves the channel locked, and the files a crash leaves are replaced by the next open.

`channel.json` is written through a file renamed over it and says where to connect:

```json
{
  "format": 1,
  "protocol": 1,
  "pid": 4242,
  "app": "AChart 0.3.0",
  "engine": "0.1.0",
  "address": "/Users/ada/Library/Application Support/AChart/dev/channel.sock",
  "token": "9f2c…64 hex digits…"
}
```

On Windows `address` is a pipe name, `\\.\pipe\achart-dev-` followed by 32 random hex digits. The
token is 32 bytes from the operating system's random source, new each time the channel opens,
written as 64 hex digits.

Closing the channel, and a clean exit, remove `channel.json` first, then the socket, then release
the lock. The host deletes only the names it created, never a path it read from a file. A command
line that finds no `channel.json`, or one whose address refuses, reports that the app isn't running
with dev mode on.

The host empties `out/` when the channel opens. A client copies what it wants to keep, and the files
of a session last until the next one starts.

**Long socket paths.** A Unix socket's path holds at most 103 bytes on macOS and 107 on Linux. If
the folder's socket path is longer, the host puts the socket in `socket_folder`, which the app picks
per platform: `$XDG_RUNTIME_DIR` on Linux and the per-user temporary folder on macOS, both already
open to the user alone. That folder is shared by every app and profile of the user, so the socket
there gets a random name, `achart-dev-` and 32 hex digits and `.sock`, as the Windows pipe does, and
`channel.json` gives it. Another channel's open never touches it, and the host deletes it on close
as the name it created. A socket a crash leaves there stays until the system empties the folder, at
logout on Linux and within days on macOS. The same checks apply to the folder. With no
`socket_folder`, or one that is too long as well, opening fails with `PathTooLong`; the host never
falls back to a shared folder such as `/tmp`.

### Who may connect

Only the user the app runs as, and only from this computer. The host never listens on TCP, and no
setting adds a TCP listener. Someone working on the computer over SSH runs the command line there,
as that user.

| Check | macOS and Linux | Windows |
|-------|-----------------|---------|
| The dev folder | Read with `symlink_metadata`; a symlink is refused. Created with mode 0700 if missing; refused if the user doesn't own it or other users can read or enter it. The host never changes the mode of a folder it didn't create | Created with an access list naming only the user if missing; refused if the user doesn't own it or its access list gives anyone but the user, `SYSTEM` and `Administrators` any access, the same rule as Unix with those two in root's place |
| The socket or pipe | Set to 0600 right after it is bound; the folder's mode covers the moment between | An access list naming only the user, `PIPE_REJECT_REMOTE_CLIENTS` so no other computer reaches it over SMB, and `FILE_FLAG_FIRST_PIPE_INSTANCE` so the open fails if the name exists |
| `channel.json` | It and its temporary file are created 0600 | Its temporary file is created with the pipe's access list, since a rename keeps the file's own |
| The host checks the client | `getpeereid` on macOS, `SO_PEERCRED` on Linux: the client must run as the user | `GetNamedPipeClientProcessId` and that process's token: the client must run as the user |
| The client checks the host | The socket's peer, read the same way, must run as the user | `GetNamedPipeServerProcessId` must give the `pid` in `channel.json`, and that process must run as the user |

A connection that fails a check closes at once. Since the client checks the host before it sends
anything, a process that recreates a stale pipe name or socket path after a crash can't pose as the
host, and never receives the token.

**The token.** The first message on a connection must be a hello with the token, within 5 seconds.
The host compares it in constant time. A wrong token or protocol gets an error and the connection
closes. The token matters only if a folder, an access list or a peer check is wrong: any process of
the user's can read `channel.json`, and the channel is meant for exactly those processes.

### Messages

Each message is one line of UTF-8 JSON, ended by `\n`. The host takes at most 4 connections at once
and refuses a fifth. A request is at most 1 MiB. The host keeps each answer under 4 MiB by paging,
and the client refuses a line over 16 MiB. A client sends requests and gets one answer for each, in
the order it sent them; the host sends nothing unasked.

```json
{"id": 1, "op": "hello", "token": "9f2c…", "protocol": 1, "client": "achart-dev 0.3.0"}
{"id": 1, "ok": {"protocol": 1, "app": "AChart 0.3.0", "engine": "0.1.0", "ops": ["app.info", "graph.nodes", "…"]}}
{"id": 7, "op": "logs.read", "args": {"plugin": "ind.sma", "after": 340, "limit": 200}}
{"id": 7, "ok": {"step": 1765700000000, "lines": […], "next": 412, "dropped": 0}}
{"id": 8, "op": "plugins.reload", "args": {"plugin": "ind.nope"}}
{"id": 8, "error": {"kind": "not-found", "message": "no plugin ind.nope is linked"}}
```

The `id` is an integer the client picks; the answer repeats it. An answer that reads the graph names
the step it read, by the step's time, as `step`. An error has a `kind` from the table and a message
for people:

| Kind | When |
|------|------|
| `bad-request` | The line isn't JSON, or the arguments don't fit the operation |
| `unknown-op` | No operation has that name in this protocol version |
| `not-found` | The node, plugin, chart, window or command doesn't exist, or the plugin isn't linked |
| `refused` | A rule below forbids it |
| `licence` | The licence record forbids exporting the rows ([ADR 0016](0016-column-metadata.md)) |
| `busy` | A permission prompt, recording or chart render already occupies the requested resource |
| `failed` | The operation ran and failed, such as a module that doesn't validate |
| `unsupported` | The operation is in the protocol, but this host doesn't offer it yet (amendment below) |

Answers that can grow, such as logs and usage, come in pages with a `next` cursor and say how many
entries the host dropped since the cursor, so a client that polls slowly knows it missed some.

**Versioning.** `protocol` is one integer, 1 to start, which the hello and `channel.json` both
carry. A new operation, a new optional argument or a new field in an answer keeps the version:
clients ignore fields they don't know and read `ops` in the hello's answer to see what exists.
Removing or renaming an operation, or changing what a field means, raises the version. A host speaks
one version, and a client that asks for another gets an error naming the host's, so an old
`achart dev` on the path says which app version it needs instead of misreading answers.

### Operations

| Operation | What it does | Built on |
|-----------|--------------|----------|
| `hello` | Checks the token and protocol, lists the operations | |
| `app.info` | The app and engine versions, the dev folder, the windows and their charts, and the latest step's time | `Windows::saved` |
| `graph.nodes` | Each node's id, kind, plugin, settings (redacted below), owner and wires | `Graph::descriptions` |
| `graph.hash` | The output hash of the given nodes, or all, at the latest step | DESIGN §7 |
| `plugins.list` | Each plugin's id, version, roles, whether the channel linked it and from which path, state (loaded, waiting for the user, failed and why), and what it asked for and was granted | `PluginFolder`, as the plugin manager shows it |
| `plugins.load` | Links a `.wasm` at an absolute path: installs it in `dev/plugins/` and loads it | `PluginFolder`, ADR 0059 |
| `plugins.reload` | Installs a linked plugin again from its path and reloads it, restarting its nodes as one undo step | `Host::begin_reload`, #261 |
| `plugins.unload` | Unloads a linked plugin and removes its install from `dev/plugins/`; its nodes stay in the workspace | #518, `Bus::dependents` |
| `logs.read` | Log lines by plugin or node, each with the step that wrote it; refused for a sensitive plugin the channel didn't link | `Logs`, #263 |
| `usage.read` | Fuel and time per node per step | `Meter` |
| `commands.list`, `commands.run` | The commands of plugins that aren't sensitive, and running one on a node | `Bus::commands`, `Bus::invoke`, #520 |
| `record.start`, `record.stop`, `record.list` | Records one node that isn't sensitive to a file in `out/` | #818 |
| `render.chart` | Draws one chart of a window to a PNG in `out/`, at a size and scale the client may give | #264 |

The operations run in the event loop between steps, as the network's reports do
([ADR 0072](0072-desktop-network-backends.md)): a connection's thread reads a request, sends it to
the loop through the `EventLoopProxy`, and writes the answer the loop hands back. Each operation
therefore sees the graph between two steps, never during one. Files the host writes for a client go
only into `out/`, and the answer gives the file's path; the command line copies it where the user
asked. The host never writes a path a client names.

**Sensitive plugins and commands.** The rules below use the definition of [ADR
0075](0075-command-palette.md): a plugin is sensitive when its manifest asks for `orders`, paper or
live, or `secrets`, whatever the user granted, and a command is sensitive when its plugin is, or
when it declares itself sensitive because it sends an order, changes a grant, or enters or uses a
key or a secret. Grants change while a plugin runs, so a rule on grants would open a broker to the
channel until the user approves it; the manifest changes only with a new module.

**Linked plugins.** A plugin the channel loads is linked: installed in `dev/plugins/<id>/` with its
own grants file, apart from the app's plugin folder. `plugins.load` refuses an id of the app's, and
`plugins.reload` and `plugins.unload` refuse a plugin that isn't linked, so a client can never
replace the code of a plugin the user installed, whatever it was granted. A path must be absolute,
so a client's working folder never decides which file the host reads. The other way round, the app's
install in the window refuses an id that is linked, and the plugin manager lists linked plugins with
the `Dev` mark and can remove them, so the user removes the linked one before installing the plugin
in the window.

**Whose an id is** (#1171). Once the app has begun to load an id, it is the app's for the rest of
the run, also if the load failed or the app has unloaded the plugin since. A tool may use any other
id, until the app takes it over: the app unloads the tool's plugin and then loads its own. The logs,
the settings and the stores of a plugin go by its id, so a tool that could take over an id the app
isn't using just now would get all of them. So:

- **A tool can't load an id of the app's.** The error says to give the plugin another id, or to
  uninstall the app's and start the app again.
- **An attempt gives no right.** A load that failed, or that the user refused, stays in
  `plugins.list` with its reason. If the id is the app's by then, it doesn't show there as a tool's.
- **A node is private unless the host saw the app add it while the tool's plugin ran.** So private
  are the nodes that came with a workspace opened since, the developer's own too, and a copy of a
  private one. An undo brings a node back as it was. `graph.nodes` shows the free text of a private
  node as a length, and a node with free text can't be recorded.
- **Whatever a tool's plugin gets as settings, the tool can read.** The plugin runs with them and
  can log them, and a tool reads its plugin's log. That includes what the user typed for a plugin
  with that id in an earlier run, if the app doesn't have that plugin any more: the settings of old
  nodes in the workspace, what the workspace, its windows and its charts set for that plugin (their
  layers), and the user's saved defaults. A new node starts with those layers and defaults, and
  `graph.nodes` and a recording then show them. Without the old nodes a developer couldn't open
  their own workspace again. The user avoids it by keeping the channel closed, or by removing the
  old nodes, layers and defaults before a tool loads such a plugin. The length in `graph.nodes` only
  keeps a tool from reading an old text by accident.
- **A tool's build doesn't upgrade what the workspace had before.** A newer settings version changes
  nodes, layers and undo steps for good. If the workspace had anything of the plugin as it was
  opened, `plugins.load` leaves the older nodes unbuilt, as they are, and says how many, and
  `plugins.reload` is refused. A workspace opened while a tool's plugin runs isn't upgraded to it
  either. A developer who wants the upgrade sends `upgrade_nodes: true`. If the workspace had
  nothing of the plugin, its nodes are the ones added since, and are upgraded without it.
- **A node that a tool's build can't run stays in the workspace,** unbuilt, with its settings, its
  owner and its wires, as a node of a missing plugin does. That goes for a reload whose module has
  other ports or refuses the settings. `plugins.list` says how many there are, and the next build
  that fits runs them again. A plugin of the app's removes such a node (ADR 0079).
- **The app's calls don't reach a tool's plugin.** `begin_reload`, `watch_plugin_file` and
  `set_approval` refuse it, so a tool's plugin never gets the app's module, nor live orders.
- **A tool's plugin runs no price feed** ([ADR 0107](0107-one-account-for-all-markets.md)). A feed's
  settings and the account that its prices reach are the user's, so the host refuses the feed until
  the app has loaded the plugin.
- **A tool's shell has a saved state of its own,** which no workspace saves. The user's shell with
  that id finds its state as it left it. The palette's store of a tool's plugin goes with the
  plugin.
- **A tool's plugin has stores of its own,** in the dev folder. Nothing on disk says who wrote a
  store, so an id's store in the workspace may be from the app's plugin of an earlier run. Three
  things differ from a plugin that the app loaded. All workspaces share the one store for each
  plugin, so if two of them have nodes that use the same keys, the plugin has to tell them apart by
  itself. A copy of a workspace doesn't have the store. And the plugin starts with an empty one once
  it is installed in the app. The host checks that none of these folders and store files is a link,
  the folders as the channel opens and all of them at each load.

A linked plugin may be granted at most `orders: paper`. The prompt offers live orders only for an
install the user makes in the window, so a module the channel can replace never holds them. A reload
of a sensitive linked plugin opens the prompt every time, even when it asks for nothing new, and its
old module keeps running until the user answers. A reload of any other linked plugin follows ADR
0059: it keeps its grants when it asks for no more. #261's file watcher reloads through the same
path and follows the same rules.

**The prompt for a channel install.** The permission prompt that `plugins.load` or `plugins.reload`
opens says "Asked for by a developer tool" under its heading, and under that the name the client
gave in its hello, in quotes since the host can't check it. The name keeps only printable ASCII
other than `"`, with whitespace and control characters as one space and anything else as `?`, and
its first 40 characters, so it can't close the quotes, break a line, reorder or stack the text
around it or push the buttons off the panel. The request answers `ok` with
`state: "waiting-for-user"`, and the client follows the plugin's state in `plugins.list`. One such
prompt is open at a time: while it waits, another load or reload fails with `busy`, as does an unload
of the plugin awaiting approval. The prompt ignores clicks for the first second it is open, so a
click meant for the window behind it can't approve it. It is answered once, and for its own file:
each prompt has a number, and an answer to one from before the channel closed does nothing. Enter
never approves, as in ADR 0059. A plugin that asks for nothing loads at once.

**Unloading.** A pending permission prompt for the plugin blocks unload with `busy`. Load, reload
and unload refuse a folder of installs or stores, or a plugin's folder in it, that is a link or a
file, and a store's file that is a link. `plugins.unload` unloads the plugin and removes its install
from `dev/plugins/`; its store stays, as after ADR 0059's removal. No operation removes a node from
the workspace. The plugin's nodes stay as nodes of a plugin that isn't loaded, which the host keeps
as it keeps them on open (DESIGN §4.7), until a `plugins.load` links the plugin again. That adds no
step to the undo history. A plugin whose manifest asks for `orders` can't be unloaded over the
channel, since its nodes may hold resting orders
([ADR 0049](0049-resting-orders-stops-and-cancels.md)), and dropping a strategy's paper orders and
positions is the user's decision; the user removes it in the window.

**Sessions.** Opening the channel loads nothing by itself. A client sends `plugins.load` again for
each plugin it wants, and a load of an id already in `dev/plugins/` installs it again from the path
given, with a reload's rules for grants, so a sensitive plugin prompts when the developer loads it,
never when the channel opens.

**Turning developer mode off** closes the channel, ends the loads and reloads that a client began,
and unloads every plugin that a client loaded. One that can't go yet stays: the running shell, one
that a plugin of the app's needs, and all of them while the palette previews a plugin or a repair is
open. Each step tries again, and until then it is still the tool's. The nodes stay in the workspace
as nodes of a plugin that isn't loaded, so a workspace saved in dev mode keeps them, and they run
again once a `plugins.load` links the plugin again. The installs and the stores stay in the dev
folder for the next session. What a linked broker keeps in its nodes' state, such as paper orders
that rest, is dropped as in a restart, and what it stored is there again. The user is the one
turning dev mode off, and the app asks before it does so while a linked broker holds paper orders.

**Running commands.** `commands.list` and `commands.run` cover plugins' commands alone. The channel
refuses the app's commands, the shell's and every sensitive command. A command the channel runs
reaches `Bus::invoke` marked as started by a developer tool, and while the host handles it every
shell host call is Denied, as outside an Input that acts (ADR 0064). Today that changes nothing,
since only a shell's own messages may make shell calls and a plugin can't invoke a command (ADR
0052); it matters once #241 lets a plugin's command invoke another command. A plugin whose command
the channel may run doesn't ask for `orders`, so the command can't send an order itself, and a live
broker's orders still wait at ADR 0031's gate for the user. A shell's Run command (ADR 0064, call
29) and the palette ADR 0075 adds are how the user runs those commands; the channel never reaches
them.

**What `graph.nodes` shows.** It lists a sensitive plugin's nodes without their settings, and
replaces every text setting of a private node, and of every plugin the channel didn't link, with its
length, since a text field may hold a token, such as a webhook URL a user pasted. Numbers, booleans
and choices show as they are.

**Recordings.** `record.start` refuses a sensitive node. A recording keeps the results of the node's
host calls (#262), but never the values its store reads return: each becomes a marker with the
value's length. A replay stops at the first store read with a recorded marker and says so, unless
the test gives the harness the store's contents itself. The manifest is fixed for a module, so a
node that wasn't sensitive when its recording started stays so; a reload that replaces it ends the
recording, and the new module's node needs its own `record.start`.

**Logs.** `logs.read` refuses a sensitive plugin the channel didn't link, since a broker may log
account ids, positions and order ids. That holds for an id of the app's whether or not its plugin is
loaded now. A linked plugin's code came from the developer, and it
could already send out what it logs under the grants the user gave it, so its logs stay readable. A
plugin never sees a secret's value (ADR 0026), so no log holds one unless a server sent it back.
`usage.read` holds only fuel and ticks, and reads every node.

**Usage.** While the channel is open the host keeps each node's usage for its last 1,000 steps, so
`usage.read` can page through steps; the meter alone keeps only the latest (ADR 0034). A `Usage` is
40 bytes, so 1,000 of them take 40 KB a node, and 8 MB for a graph of 200 nodes, 4% of ADR 0070's
200 MB for the desktop host. The ring goes when the channel closes.

### What the channel never does

No operation will ever do these, whatever protocol version it ships in, and a request that tries
gets `refused` or `unknown-op`:

- Answer, open on its own or close a trust screen: the permission prompt, the order confirmation,
  key entry, arming a live broker, the panic button and safe mode stay with the user in the
  window. The channel sends no input events and can't press the host's reserved chords.
- Grant, widen or edit a plugin's permissions, its `user-hosts`, or a grants file, or load,
  reload or unload a plugin it didn't link.
- Read a secret's value, the trust mark, the preferences file, or a plugin's store, which may hold
  tokens a plugin saved.
- Send, cancel or change an order, run a sensitive command, or edit, wire, record or unload a node
  of a plugin whose manifest asks for `orders`, paper or live, or read the logs of a sensitive
  plugin it didn't link.
- Run a command of the app or the shell.
- Read or change the app's broker program settings or broker IDs. The engine knows nothing of
  them, and the app adds no operation that does.
- Write a file outside `out/`, `dev/plugins/` and the plugins' stores in the dev folder, or run code
  other than a plugin that went through the install above.

Editing a node's settings or wires is left out of version 1 as well. It is safe for most nodes, but
each edit needs its own rule for broker nodes, and loading, reloading and reading cover what
achart-app#9 asks for. It can be added later as a new operation without a protocol change.

`render.chart` and `record.start` check the licence record (ADR 0016) and refuse with `licence` when
it forbids exporting the rows, as #262 and #264 require.

### The `Dev` mark

While the channel is open, the host's title bar shows `Dev` beside the `color.live` and
`color.paper` marks, and with the system title bar the host adds ` (Dev)` to the window's title.
Plugins and shells can't draw over the host's title bar or hide it (ADR 0064), so the user always
knows another process may be steering the app.

### Deterministic answers for agents

An agent needs answers that come out the same every time it asks about the same state. Answers list
nodes, plugins and commands sorted by id in byte order, and log lines in the order they were
written, and the host writes each object's keys in a fixed order. Each answer that reads the graph
names its step. The only wall-clock values are the ticks in `usage.read` and the `step` field, and
both are labelled. `graph.hash` gives the output hash a replay compares, so an agent checks a change
against the live graph without reading every row.

A recording replays in the plugin's own tests, through #262's harness in `achart-host-wasmtime`'s
`testing` feature, with no app, window, network or live data, limited by fuel only (DESIGN §7). The
same recording and module give the same outputs and hash on every run and every machine, so that is
where an agent checks a plugin's output. No channel operation replays, and the channel's client
crate doesn't link wasmtime; an app whose command line wants to replay without `cargo test` runs the
harness in its own binary, which links the host already.

`render.chart` draws the chart as the window shows it at that step, and its answer gives the step's
time and the output hash of the nodes the chart draws, so the agent knows what state the picture
shows. The same state at the same size and scale gives the same pixels on the same computer. Another
GPU or driver can move antialiased edges, so tests compare renders with a tolerance or compare
hashes. A picture that must match across machines is drawn headless from a recording, which is
follow-up work with #22.

### Cost

While the channel is closed there is no thread, socket, file or usage ring, and the run loop never
receives a channel event, so ADR 0070's budgets, measured with the channel closed, still hold.

While it is open, one thread waits on the listener and one on each connection, all blocked in the
operating system until a client writes. Most operations take under 1 ms of the loop: they copy what
they read, and the connection's thread encodes the answer, so a large page of logs costs the loop a
copy. Three take longer and are kept off the frame where they can be:

- `plugins.load` and `plugins.reload` compile the module on a worker thread, as ADR 0071's
  `module_compiler` does, and the loop only swaps the nodes once it is ready. `Host::load_plugin`
  compiles on the loop, 404 ms for the SMA plugin (ADR 0071), so the channel uses
  `Host::begin_load` (#519, see the amendment below).
- `graph.hash` hashes every output it names on the loop, which takes time in proportion to their
  rows. For the large workspace of ADR 0070 it must fit one 8 ms frame, or it moves to a copy
  hashed on a worker.
- `render.chart` draws one frame offscreen on the loop, within ADR 0070's frame budget for the
  chart's rows, and encodes the PNG on another thread.

#412's profile adds a run with the channel open and a client reading logs and usage four times a
second, which must stay within the same frame budgets.

**Closing.** Dropping the handle removes `channel.json`, wakes the listener's thread by connecting
to it (or to the pipe on Windows), shuts down each connection, which ends its thread's blocked read,
and joins the threads before it removes the socket and releases the lock.

## Consequences

- `achart dev` and any other app's tools speak one documented protocol through
  `achart-dev-channel`, and the app writes no socket, pipe or discovery code of its own.
- The engine gains two crates, `achart-dev-channel` and `achart-json`, each needing an entry in
  `scripts/check-layering.sh`.
- New direct dependencies, none added yet, each needing the user's approval: `libc` on Unix for
  `getuid`, `getpeereid` and `SO_PEERCRED`; `windows-sys` 0.61 on Windows for the pipe, its access
  list and the peer's process and user; and `getrandom` 0.4 in `achart-desktop` for the token and
  the pipe name. All three are already in the lock file through other crates. The client needs no
  random source. #264 uses `png` to encode the GPU's RGBA bytes. The instance lock uses `std`.
- Each sibling issue (#261 to #264) adds its operations to the table above as it lands, without a
  protocol change.
- The rules in "What the channel never does" bind every future operation. A new one is reviewed
  against them, and #522 tests each rule, so a change that breaks one fails CI.
- Clients poll for logs and usage. If polling proves too slow for a live log view in a terminal,
  a later version can add a subscription that pushes lines, as a new operation.

## Amendment: who started an invocation (#520)

`achart_host::InvokedBy` says who started an invocation: `User` (a keybinding, a menu entry, the
palette or a shell's Run command), `App` (the app on its own) or `DeveloperTool` (the channel).
`Bus::invoke`, `Bus::invoke_node` and `PluginShell::command` take it, and each `Unreached` that
`Bus::deliver` returns carries it, so the app tells whoever ran a command that did nothing: the
channel answers the tool, and the user sees a notice only for their own.

**It stays in the host.** The decision above asks only that the host deny shell calls. It asks
nothing of plugins. An `Invocation` encodes as before, so a node can't tell who ran its command, and a
plugin can't behave one way for a developer tool and another for the user, which would let a
developer test a path users never take. A plugin that needs to know waits for an ADR that adds
it to the ABI.

**Where the denial lands.** The denial in "Running commands" covers the shell's own calls, 17 to
33, during a shell command a developer tool started. Each is refused as Denied with a message that
says a developer tool started the command. The host still answers a log, a measure and a command
state then. A `User` or `App` command acts as before. A node's invocation isn't affected, since a
node never makes shell calls (ADR 0064).

**No `Plugin` origin.** A plugin can't invoke a command (ADR 0052). When #241 lets one, the
invocation it starts takes the `InvokedBy` of the invocation its node was handling, so a developer
tool's command can't reach a shell call through a plugin's. #241 decides how the host tracks that,
since a node reads its invocations in its next update rather than in a call the host brackets.

The desktop host's `Keymap::press`, `run_command`, `shell_command` and a shell's Run command pass
`User`. The channel's `commands.run` (#516) passes `DeveloperTool`.

## Amendment: loads that compile off the event loop (#519)

`Host::load_plugin` reads a plugin's sections, compiles its module and puts it among the loaded
plugins in one call on the event loop. A large plugin the module cache doesn't hold stalls every
window for the compile, and a `plugins.load` from the channel, an install in the window or #261's
watcher would each do it while the user works.

**The split.** `Host::begin_load(wasm, approved)` does on the loop what is cheap and can be
refused at once: it reads the manifest, settings schema, services and commands, picks the role,
and refuses an id that is loaded (`AlreadyLoaded`) or compiling (`Compiling`). It then hands the
bytes to a worker thread, which compiles them through the runtime's `ModuleCompiler`, or takes
them from the module cache, sends the module back over a channel and rings a `Wake`, as the
network's workers and the file dialogs do. The event loop wakes with its own event, calls
`Host::finish_loads`, which puts each plugin among the loaded ones as `load_plugin` does, and
passes each result to `App::plugin_loaded` (and `MultiWindowApp::plugin_loaded`), after which the
bus delivers. The loop's share of a load is reading the sections, which steps over the code
section without decoding it, and inserting the plugin into two maps and the bus; Cranelift's
404 ms for the SMA plugin runs on the worker.

**While it compiles.** The plugin isn't loaded: its manifest, grants and nodes aren't there, and
`add_node` refuses it. `Host::is_compiling` says it is compiling, which the channel's
`plugins.list` reports as the plugin's state. A second load of the same id, through either call,
fails with `DesktopError::Compiling`, which the channel answers as `busy`.

**Cancelling.** `Host::cancel_load`, or `Host::unload_plugin` on a plugin that is compiling,
forgets the load. Cranelift can't be stopped, so the worker runs to the end; the module it sends
carries the load's number, and `finish_loads` drops a module whose load was cancelled or begun
again. Dropping the host drops the channel's receiver, so a worker that ends after the app closes
sends into nothing. The module cache keeps what a cancelled load compiled, so loading the plugin
again doesn't compile it again.

**Errors.** A module that doesn't compile comes back as `DesktopError::Plugin` in
`PluginLoaded::result`, and the host is as it was before the load began. No other load can take the id while the module compiles, since both calls refuse
it with `Compiling`.

**Order and determinism.** The journal doesn't record a load, because a load isn't a graph edit.
Modules arrive in the order the workers finish, and `finish_loads` installs them between steps,
so a step sees a plugin either loaded or not.

**The synchronous call stays.** `load_plugin` keeps compiling on the caller's thread: a launch
loads its plugins before the first frame, from the cache after the first launch (ADR 0071), and
the tests and simple apps load before any window opens. The two share their code, and refuse each
other's id while a load compiles.

**Reloads.** `begin_load` refuses an id that is loaded, so it starts no reload itself. #261 adds
the reload on the same machinery: it begins a compile of the new module for a loaded id, keeps
the old module running while the worker compiles, and swaps the nodes (ADR 0034) when the new
module arrives. A module that doesn't compile then leaves the old one running, and its error
reaches the app as a load's does.

## Amendment: reloading a plugin and watching its file (#261)

`Host::begin_reload(plugin, wasm, approval)` reloads a loaded plugin from a new build of its
module, for `plugins.reload`, an upgrade while the app runs (#364) and the file watch below.

**On the loop, before the compile.** It reads the module's sections as `begin_load` does and
refuses, with the old module running on: a plugin that isn't loaded (`UnknownPlugin`), one
whose load or reload is compiling (`Compiling`), and, as `DesktopError::Reload`, a module whose
manifest names another plugin, whose nodes take another role, whose settings version cannot be
upgraded live, or that asks for a permission the approval doesn't cover. The approval is the
`Approval` the app keeps for the plugin, and the last check is ADR 0059's: the module asks for
more when `Approval::newly_asked` isn't empty. The app then shows the permission prompt and
begins the reload again with the approval the user gives, so a reload never widens grants
without the user, and a permission they declined doesn't make them answer again. A higher settings
version can migrate live for a node plugin (compute, sink or panel) with no open catalog
or palette instance, or for a standalone series plugin. Downgrades, shells, tools and
plugins combining series with another role still need a restart.

**On a settings upgrade (#331).** The host resolves the plugin's layers when compilation
finishes, including inactive rules and nodes that failed to build on open. It starts each
candidate once and chooses replacement outputs by key and tags, preferring the old port.
Inputs keep their port numbers. A node left unbuilt on open also keeps its saved output
port because it has no old schema to match. A node whose owner is gone or whose settings
or layers are newer than the replacement stays unbuilt. Restoring the owner alone does
not migrate the node. Save and reopen the workspace with the owner present, or upgrade
again to a compatible version. Pending wires wait if an endpoint is still absent or the
user has since connected the input. The graph checks the required
wires after deriving schemas, restores the reserved slots with their owners and checks
both history stacks against the original layers (ADR 0062). The host publishes the links,
module, commands and services only on success. A failure keeps the running graph; files
and external calls from Init can still change. The report names activated nodes, lost
settings and discarded history. The next save keeps a backup of the original, as after a migration
on open.

**When a load finds an older version's settings.** `load_plugin`, `begin_load` and
`load_series_plugin` run the same migration if a kept node, a series, a layer or an undo step
holds another settings version of the plugin. The nodes and wires go back in one migration, so
one node that can't start leaves them all unbuilt with their saved settings, and the plugin is
loaded for new nodes. Series start at the next frame, as after an open.
`Host::take_load_upgrades` returns one `LoadUpgrade` for each migration. Since no old instance has
to stop first, this covers a plugin with node and series roles, which a reload refuses.

**When a module at the same settings version arrives.** `finish_loads` swaps it in where
`begin_load`'s modules are installed: the plugin's commands and services on the bus become the new
module's, and the host restarts what runs the plugin with `set_approval`'s machinery (ADR 0079). The
plugin's nodes start again from their descriptions in one undo step labelled `Reload` and the
plugin's name, roots first, and a node that doesn't start on the new module is removed in that step.
If a developer tool loaded the plugin, it stays unbuilt instead. Its open catalog starts again with
the settings it opened with. If the plugin is the app's shell, the host saves the shell's state and
starts it again with it; a running shell whose new instance doesn't start keeps its old one.
`PluginLoaded::result` is `Ok(Some(Reloaded))` with what started again, or the compile's error with
the old module still running. `unload_plugin` cancels a reload that is compiling and unloads the
plugin; an unload it refuses leaves the reload compiling.

**The kind stays the plugin's id.** ADR 0034 makes a module version its own kind, so a replay
and an undo build the module each step ran. The desktop host names a plugin's nodes, catalog,
settings sections, grants and workspace entries by the plugin's id, and keeps one module per
plugin, so a versioned kind would need a second name for every one of them. A reload therefore
restarts the nodes from the same descriptions, as ADR 0034's `Graph::restart` option allows: an
undo or a replay across a reload builds the nodes on the module loaded then. For a plugin
author iterating on a build that is the module they want to see; a replay that must match a
recorded run is made with the module it recorded.

**Watching the file.** `Host::watch_plugin_file(plugin, path, approval)` starts a thread that
reads the file's length and modification time every 200 ms (`WATCH_INTERVAL`). When they have
changed and then held for one interval, it reads the file and sends it to the loop, and
`finish_loads` begins the reload with the watch's approval; a refusal reaches
`App::plugin_loaded` as the reload's result. A build that writes the file in parts within an
interval of each other therefore reloads once, between one and two intervals after it ends, and
a build that arrives while the previous one compiles takes its place. Polling is one `metadata`
call per watched file every 200 ms and needs no new dependency; the platforms' file events would
each need code of their own or a watcher crate. `unwatch_plugin_file` and `unload_plugin` stop
the watch. A file past `MAX_PLUGIN_BYTES` isn't read.

**Series plugins (#644).** A series plugin is loaded apart from these, into the host's series
kinds (ADR 0065), and `begin_reload` and `watch_plugin_file` reach it too: a plugin that is only a
series, or one with node and series roles. The module must keep the series role. A series
runs with no permissions, so the approval is checked only for a plugin that is also a node plugin.

For a higher settings version, both manifests must list only the series role. The host checks
again when compilation finishes, including for nodes of that kind added or left unbuilt in
the meantime. It resolves layers and series settings as on open (ADR 0062). A cache from
a newer version stays untouched and takes no part in the upgrade. A cache without a version
binds as saved. A malformed cache at a supported version stops the upgrade.

The host starts the new module even if no series is live. A startup trap stops the upgrade.
As on load, refusing Bind with defaults and no inputs only excludes the kind from the chart
types. A live series may supply settings and inputs that the probe lacks.

Before committing, the host starts each replacement and calls `PreparedSeries::bind` with
the proposed settings and current outputs. Outputs without a schema wait for one as at a
frame (ADR 0065). A failure to compile, resolve, start, bind a replacement, fit available
outputs or commit leaves the graph, history, module and running instances in place.
File writes and external service calls cannot be undone.

`Graph::migrate_series` journals the new settings and layers outside undo history, preserving
ids, order, bound outputs, owners and placements. The host checks both history stacks against
the original layers and series versions, even for a kind with no live series. Loss reports
and backups follow the node upgrade rules above. After commit the host drops all old instances
of the kind. `PreparedSeries::install` installs the bound replacements and requests all rows
for their first Feed. A newer cache has no prepared replacement. At the next frame the new
module tries its unchanged bytes normally. If Bind fails, the host reports a series problem
and keeps the saved bytes and version. As with Feed and Draw failures, this does not undo
the upgrade (ADR 0065).

At the same settings version the host drops the running series of the kind when the module
arrives. Each starts on the new module at the next frame with the settings the graph holds.
Starting the series again changes nothing in the graph and adds no undo step: the `Reload` step
holds the restarted nodes only, and undoing it, or any step before it, leaves the series on the
new module. `Reloaded::series` lists the series that start again.

## Amendment: the client gives up on a host that doesn't answer (#609)

The client blocked in its write and its read with no deadline, so a host that accepted the
connection and then never answered, such as one whose event loop is stuck or a fake server, hung
`Client::connect`, `Client::request` and the command line built on them.

Each exchange now has a deadline. The hello gets 5 seconds, the same as the host's limit for
receiving it. A request gets 10 seconds by default, and `Client::set_timeout` changes that for
later requests. The deadline covers writing the request and reading the whole answer, so a host
that sends its answer a byte at a time can't stretch it.

Every operation in the table answers within a frame or two, and a load or reload that opens the
permission prompt answers at once with `waiting-for-user`, so one timeout fits every request of
version 1. A later operation that waits for the user should answer at once and let the client
poll, as loads do, rather than need a longer timeout.

A request that runs out of time fails with `ClientError::Timeout`. Its answer may still arrive,
and reading it as the next request's would give that request the wrong answer. So after a
timeout, or any other error once a request has started, the client closes the connection, and
later requests fail with `ClientError::Unusable` without sending anything. The caller connects
again.

On macOS and Linux each read and write sets the socket's timeout to the time left before the
deadline. On Windows a pipe opened as a `File` has no timeouts, so there were two ways to add
one.

**Overlapped I/O.** The client opens the pipe with `FILE_FLAG_OVERLAPPED`, starts each
`ReadFile` or `WriteFile` with an event, and waits on the event for the time left. On a timeout
it cancels the read or write with `CancelIoEx` and waits for the cancel to finish before the
buffer is freed.

**A thread for reading.** A thread reads lines into a channel, and the client waits with
`recv_timeout`. A write to a host that stopped reading still blocks, so writes would need a
thread too. A thread blocked in a synchronous read can't be stopped, because closing the handle
under it may block as well, so every timeout would leave a thread behind.

The client uses overlapped I/O. It runs on the calling thread, leaves nothing running after a
timeout, and needs only one more `windows-sys` feature, `Win32_System_IO`.

[vision]: https://github.com/TJKDev1/achart-app/blob/main/docs/VISION.md
[neutrality]: https://github.com/TJKDev1/achart-app/blob/main/docs/NEUTRALITY.md

## Amendment: the first operations (#516)

#516 ships the first operations before the issues the table builds some of them on: #263's
logs by plugin, #518's unload, #519's compile off the loop, #520's mark on an invocation and
#521's prompt. This records how each works with what the host has.

**Logs.** Each log line names the plugin, and the node if it is one, that wrote it
(`LogLine::source`): the host gives each instance's services a log made with
`Logs::written_by`, which names the node once the graph has given it an id. A node the graph
builds itself, in a load, an undo or a restart, is named from Init on; one the app adds is named
from its first update, so its Init lines have a plugin and no node. While the channel is open the
log also keeps a numbered history under the same limits, 1,000 lines and 1 MiB, which
`logs.read` pages through and the app's `take` never empties. `logs.read` takes a plugin, a node,
`after` and `limit`, refuses a sensitive plugin asked for by name, and leaves sensitive plugins'
lines out of every other answer. Each line also says who wrote it and when (#983,
[ADR 0014](0014-host-calls.md)).

**Usage.** The history of each node's usage reads the meter with `Meter::latest` after each step,
which leaves the latest usage for the app's `take`. `usage.read` with a node pages through its
entries, numbered from 1; without one it gives each node's newest entry.

**Cursors.** Each opening of the channel has a new random `session`, which `logs.read` and
`usage.read` answer with and a client may send back. A cursor from another session, or one past
the newest number, isn't one of the history's numbers: the page starts from the oldest kept entry
and the answer says `reset: true`, so a client polling across a restart of dev mode never skips
lines without knowing. Usage entries are numbered per node through every rebuild of the node, and
a node the history starts keeping numbers above every number given before, so a removed node's
cursor never reads as a new node's.

**`app.info`.** The windows and their charts are the app's, so the event loop passes them in when
it answers: the titles the app lists, and the charts and panels of an app built on `Windows`,
which it returns from `MultiWindowApp::chart_windows`.

**Optional operations.** The hello's `ops` lists the operations the host implements. A listed
operation can return `unsupported` when the app lacks a feature it needs. For example,
`render.chart` returns `unsupported` if the app exposes no chart windows. A new error kind
keeps the protocol version, since a client shows a kind it doesn't know by its message.

**The prompt for a channel install.** The event loop hands the permission prompt that `plugins.load`
or `plugins.reload` opens to the app, since the host draws no screens: it gives it to
`MultiWindowApp::developer_tool_prompt` after it answers the channel's requests, and the app shows
it and passes it back to `Host::answer_dev_prompt` with the user's decision. By default the app
refuses the plugin, since an app that shows no prompt can't ask the user. The prompt is labelled
with the client's name from its hello. `plugins.reload` builds on #261's `Host::begin_reload`, so
the old module keeps running until the new one has compiled, and a reload that asks for more than
the plugin's approval waits for the prompt instead.

**The `Dev` mark.** The live and paper marks the title bar would show it beside don't exist yet,
so while the channel is open every window's system title ends in ` · Dev`, and
`Host::dev_channel_open` tells a shell, which draws its own title bar, to show its mark. #627
draws the mark in the host's title bar beside the live and paper marks once those exist.
