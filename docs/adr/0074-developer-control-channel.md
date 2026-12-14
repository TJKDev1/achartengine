# 0074: A local control channel for developer tools

- Status: accepted
- Date: 2026-12-14
- Issue: #260
- Work: #261 (reload from a watched file), #262 (recordings), #263 (step times on log lines) and
  #264 (PNG renders) each add the operations below that they build on
- Amends: [ADR 0035](0035-workspace-json.md) (its JSON reader and writer move to a crate of their
  own) and [ADR 0064](0064-shell-role.md) (the host's title bar shows a `Dev` mark while the
  channel is open)

## Context

achart-app's developer mode (achart-app#9) gives plugin authors an `achart dev` command line. A
person in a terminal, a script and a coding agent such as Claude Code or Codex run the same
commands and can ask for JSON answers. With it they load a plugin into the app they have open,
reload it after a build, read its logs and timings, inspect the graph, record a node to replay in
a test, and look at a chart as a PNG. Every one of those needs a way into a running
`achart-desktop` host from another process on the same computer. The engine has none.

Any app on the engine that offers dev tools needs the same way in, so by the rule of
[ADR 0023](0023-open-app-and-desktop-host.md) the channel and its operations belong in the
engine, and the toggle, panels and command line that use them belong in the app.

The channel must not become a way around the trust model. The user approves a plugin's
permissions on a trust screen ([ADR 0059](0059-plugin-installs-and-grants.md)), arms a live
broker by hand ([ADR 0031](0031-order-ports-and-arming.md)), enters keys that plugins never see
([ADR 0026](0026-secrets.md)), and recognises the host's screens by a trust mark that plugins
can't read (achart-app VISION §3). A process that can talk to the host must not be able to do
any of these for the user. It must also not tilt the app's broker programs (achart-app
NEUTRALITY), and must cost nothing while dev tools are off, against the budgets of
[ADR 0070](0070-performance-budgets.md).

The host already has most of what the commands read: `Graph::descriptions`, each node's `Logs`
and `Meter` ([ADR 0034](0034-node-usage-and-hot-reload.md)), `reload`, `PluginFolder`, the bus's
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

1. **The operating system's checks plus a token**: the socket's folder only the user can open,
   or the pipe's access list naming only the user, and a random token from a file only the user
   can read, sent first on every connection.
2. **The operating system's checks alone.** One mistake in a folder's mode or a pipe's access
   list would open the channel to other users with nothing behind it.
3. **Checking the peer's user id** on each connection as well. On Unix it needs `libc` calls that
   differ between macOS and Linux, and the folder already stops every other user before a
   connection exists.

## Decision

A local socket, JSON lines and the operating system's checks with a token: option 1 in each
case. The channel is off unless the app opens it, and the app opens it only in developer mode.

### Where the code goes

A new crate, `achart-dev-channel`, holds what both ends share: the message types, reading the
discovery file, and a blocking client that connects, says hello and sends requests. It is native
only and depends on `achart-json` and, on Windows, `windows-sys`, so the app's CLI links it
without wasmtime, wgpu or winit. `achart-desktop` depends on it and holds the server: the
listener, the token, the operations and the `Dev` mark.

`achart-json` is `achart-workspace`'s JSON value tree, parser and writer moved into a `no_std`
crate of their own, unchanged, so the workspace and the channel share one JSON implementation and
the engine still has no serialization library. The channel depending on `achart-workspace` for
its JSON would have linked a workspace format into every client.

The app keeps the rest: the developer mode setting and where it is saved, the folder it passes
to the host, the `achart dev` command line with its arguments and its output for people, the dev
panels, and the docs page that agents read. The dev panels run inside the app and read the host's
API directly; the channel is for other processes.

### Opening and finding the channel

`Host::open_dev_channel(folder)` opens the channel and returns a handle; dropping the handle
closes it. The app passes a folder of its own, such as `dev` in its data folder: like the plugin
folder (ADR 0059), the host reads no environment variable or platform folder. While the channel
is open the folder holds:

```text
dev/
  channel.json   how to connect: written last, removed first
  channel.sock   the socket, on macOS and Linux
  out/           PNG renders and recordings the host writes for clients
```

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

On Windows `address` is a pipe name, `\\.\pipe\achart-dev-` followed by 32 random hex digits, so
another process can't guess it and create the pipe first. The token is 32 bytes from the
operating system's random source, new each time the channel opens, written as 64 hex digits.

If `channel.json` already names an address that accepts a connection, another instance owns the
channel, and opening fails with `AlreadyOpen`. If nothing answers there, the files are left from
a crash, and the host replaces them. Closing the channel, and a clean exit, remove
`channel.json` first and then the socket. The CLI that finds no `channel.json`, or one whose
address refuses, reports that the app isn't running with dev mode on.

### Who may connect

Only the user the app runs as, and only from this computer.

On macOS and Linux the host creates the folder with mode 0700 if it is missing, and refuses to
open the channel if the folder isn't owned by the user or other users can read or enter it; it
never changes the mode of a folder it didn't create. The socket is set to 0600 right after it is
bound, and the folder's mode covers the moment between. `channel.json` is 0600. A socket path
longer than the platform allows (103 bytes on macOS and 107 on Linux, plus the final zero byte)
fails with `PathTooLong` rather than moving the socket to a shared folder such as `/tmp`.

On Windows the pipe is created with an access list that names only the user's own account, with
`PIPE_REJECT_REMOTE_CLIENTS` so no other computer reaches it over SMB, and with
`FILE_FLAG_FIRST_PIPE_INSTANCE` so the open fails if the name exists. `channel.json` is written
with an access list that names only the user.

The host never listens on TCP, and no setting adds a TCP listener. Someone working on the
computer over SSH runs the CLI there, as that user.

The first message on a connection must be a hello with the token, within 5 seconds. A wrong
token or protocol gets an error and the connection closes. The token only matters if a folder or
access list is wrong: any process of the user's can read `channel.json`, and the channel is meant
for exactly those processes. The host takes at most 4 connections at once and refuses a fifth.

### Messages

Each message is one line of UTF-8 JSON, ended by `\n`. A request is at most 1 MiB. A client
sends requests and gets one answer for each, in the order it sent them; the host sends nothing
unasked.

```json
{"id": 1, "op": "hello", "token": "9f2c…", "protocol": 1, "client": "achart-dev 0.3.0"}
{"id": 1, "ok": {"protocol": 1, "app": "AChart 0.3.0", "engine": "0.1.0", "ops": ["app.info", "graph.nodes", "…"]}}
{"id": 7, "op": "logs.read", "args": {"plugin": "ind.sma", "after": 340, "limit": 200}}
{"id": 7, "ok": {"lines": […], "next": 412, "dropped": 0}}
{"id": 8, "op": "plugins.reload", "args": {"plugin": "ind.nope"}}
{"id": 8, "error": {"kind": "not-found", "message": "no plugin ind.nope is loaded"}}
```

The `id` is an integer the client picks; the answer repeats it. An error's `kind` is one of
`bad-request`, `unknown-op`, `not-found`, `refused` (a rule below forbids it), `licence` (the
licence record forbids exporting the rows, ADR 0016), `waiting-for-user` (a trust screen is open
for it) and `failed`, and the message is for people. Answers that can grow, such as logs and
usage, come in pages with a `next` cursor and say how many entries the host dropped since the
cursor, so a client that polls slowly knows it missed lines.

**Versioning.** `protocol` is one integer, 1 to start, which the hello and `channel.json` both
carry. A new operation, a new optional argument or a new field in an answer keeps the version:
clients ignore fields they don't know and read `ops` in the hello's answer to see what exists.
Removing or renaming an operation, or changing what a field means, raises the version. A host
speaks one version, and a client that asks for another gets an error naming the host's, so an
old `achart dev` on the path says which app version it needs instead of misreading answers.

### Operations

| Operation | What it does | Built on |
|-----------|--------------|----------|
| `hello` | Checks the token and protocol, lists the operations | |
| `app.info` | The app and engine versions, the dev folder, the windows and their charts, and the latest step's time | `Windows::saved` |
| `graph.nodes` | Each node's id, kind, plugin, resolved settings, owner and wires | `Graph::descriptions` |
| `graph.hash` | The output hash of the given nodes, or all, at the latest step | DESIGN §7 |
| `plugins.list` | Each plugin's id, version, roles, path it was loaded from, state (loaded, waiting for the user, failed and why), and what it asked for and was granted | `PluginFolder`, as the plugin manager shows it |
| `plugins.load` | Installs a `.wasm` from a path and loads it | `PluginFolder`, ADR 0059 |
| `plugins.reload` | Installs the plugin again from the path it was loaded from, gives it a new kind and reloads its nodes as one undo step | `reload`, #261 |
| `plugins.unload` | Removes the plugin's nodes as one undo step and unloads it; refused while loaded plugins need a service only it provides | `Bus::dependents` |
| `logs.read` | Log lines by plugin or node, each with the step that wrote it | `Logs`, #263 |
| `usage.read` | Fuel and time per node per step | `Meter` |
| `commands.list`, `commands.run` | The plugins' commands, and running one on a plugin's node | `Bus::commands`, `Bus::invoke` |
| `record.start`, `record.stop`, `record.list` | Records one node to a file in `out/` | #262 |
| `render.chart` | Draws one chart of a window to a PNG in `out/`, at a size and scale the client may give | #264 |

The operations run in the event loop between steps, as the network's reports do
([ADR 0072](0072-desktop-network-backends.md)): a connection's thread reads a request, sends it to
the loop through the `EventLoopProxy`, and writes the answer the loop hands back. Each operation
therefore sees the graph between two steps, never during one. Files the host writes for a client
go only into `out/`, and the answer gives the file's path; the CLI copies it where the user asked.
The host never writes a path a client names.

`plugins.load` and `plugins.reload` follow ADR 0059 exactly. A plugin that asks for nothing, or
for nothing beyond its earlier approval, loads at once. Otherwise the permission prompt opens in
the window, the answer is `waiting-for-user`, and `plugins.list` shows the plugin waiting until
the user decides there. An upgrade that asks for more keeps its old grants until then.

While the channel is open the host keeps the last 1,000 usages of each node, so `usage.read` can
page through steps; the meter alone keeps only the latest (ADR 0034). The ring goes when the
channel closes.

### What the channel never does

No operation will ever do these, whatever protocol version it ships in, and a request that tries
gets `refused` or `unknown-op`:

- Answer, open on its own or close a trust screen: the permission prompt, the order confirmation,
  key entry, arming a live broker, the panic button and safe mode stay with the user in the
  window. The channel sends no input events and can't press the host's reserved chords.
- Grant, widen or edit a plugin's permissions, its `user-hosts`, or the grants file.
- Read a secret's value, the trust mark, the preferences file, or a plugin's store, which may hold
  tokens a plugin saved.
- Send, cancel or change an order, or edit, wire or record a node of a plugin granted `orders`,
  paper or live. `commands.run` refuses the commands of such a plugin, since a broker's command
  can place orders.
- Read or change the app's broker program settings or broker IDs. The engine knows nothing of
  them, and the app adds no operation that does, so the channel treats every exchange plugin the
  same (achart-app NEUTRALITY rules 2 and 5).
- Write a file outside `out/` and the plugin folder, or run code other than a plugin that went
  through the install above.

Editing a node's settings or wires is left out of version 1 as well. It is safe for most nodes,
but each edit needs its own rule for broker nodes, and loading, reloading and reading cover what
achart-app#9 asks for. It can be added later as a new operation without a protocol change.

`render.chart` and `record.start` check the licence record (ADR 0016) and refuse with `licence`
when it forbids exporting the rows, as #262 and #264 require.

### The `Dev` mark

While the channel is open, the host's title bar shows `Dev` beside the `color.live` and
`color.paper` marks, and with the system title bar the host adds ` (Dev)` to the window's title.
Plugins and shells can't draw over the host's title bar or hide it (ADR 0064), so the user always
knows another process may be steering the app. The app's settings toggle is the way to turn the
channel off.

### Deterministic answers for agents

An agent needs answers that come out the same every time it asks about the same state:

- Answers list nodes by id, plugins and commands by id in byte order and log lines in the order
  they were written, and the host writes each object's keys in a fixed order. The only wall-clock
  values are the ticks in `usage.read` and the latest step's time, and both are labelled.
- `graph.hash` gives the output hash a replay compares, so an agent checks a change against the
  live graph without reading every row.
- A recording replays outside the app. The CLI runs it through the engine's replay harness (#262)
  in its own process, with no window, network or live data, limited by fuel only (DESIGN §7), so
  the same recording and module give the same outputs and hash on every run and every machine.
  That is where an agent checks a plugin's output, and no channel operation replays.
- `render.chart` draws the chart as the window shows it at that step, and its answer gives the
  step's time and the output hash of the nodes the chart draws, so the agent knows what state the
  picture shows. The same state at the same size and scale gives the same pixels on the same
  computer; another GPU or driver can move antialiased edges, so tests compare renders with a
  tolerance or compare hashes. A picture that must match across machines is drawn headless from a
  recording, which is follow-up work with #22.

### Cost

While the channel is closed there is no thread, socket, file or usage ring, and the run loop never
receives a channel event, so the closed channel costs nothing and the budgets of ADR 0070 are
measured that way.

While it is open, one thread waits on the listener and one on each connection, all blocked in the
operating system until a client writes. An operation takes at most 1 ms of the loop for anything
but `render.chart`: it copies what it reads, and the connection's thread encodes the answer, so a
large page of logs costs the loop a copy. `render.chart` draws one frame offscreen, within ADR
0070's frame budget for the chart's rows, and encodes the PNG on another thread. #412's profile adds a run with the
channel open and a client reading logs and usage four times a second, which must stay within the
same frame budgets.

## Consequences

- `achart dev` and any other app's tools speak one documented protocol through
  `achart-dev-channel`, and the app writes no socket, pipe or discovery code of its own.
- The engine gains two crates, `achart-dev-channel` and `achart-json`, each needing an entry in
  `scripts/check-layering.sh`. `achart-desktop` and the client take `windows-sys` on Windows and a
  source of random bytes such as `getrandom`, both already in the lock file through other crates;
  adding them as direct dependencies still needs the user's approval.
- Each sibling issue (#261 to #264) adds its operations to the table above as it lands, without a
  protocol change.
- The rules in "What the channel never does" bind every future operation. A new one is reviewed
  against them, and an operation that would break one doesn't go in.
- A crash leaves `channel.json` and the socket behind; the next open replaces them, and clients
  find nothing listening in the meantime.
- Clients poll for logs and usage. If polling proves too slow for a live log view in a terminal,
  a later version can add a subscription that pushes lines, as a new operation.
