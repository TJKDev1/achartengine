# Developer control channel

A tool running as the same user can inspect a desktop app and try a plugin build while the
app runs. The app opens the channel with `Host::open_dev_channel`. Look for ` · Dev` in the
window title. [ADR 0074](adr/0074-developer-control-channel.md) explains the access checks.

## Connect

Read `channel.json` in the dev folder the app chose. The host removes it when the channel
closes. In Rust, pass the folder to `Discovery::read`, then pass the discovery record and
your tool's name and version to `Client::connect` (see [achart-dev-channel][client]).

| Field | Meaning |
| --- | --- |
| `format` | Integer version of this file's layout, currently 1. |
| `protocol` | Integer version of the messages, currently 1. |
| `app`, `engine` | Strings: the app's name and version, and the engine version. |
| `address` | Unix socket path on macOS and Linux, named pipe name on Windows. |
| `pid` | Host process id. On Windows check that this process serves the pipe. |
| `token` | 64 hex digits, new each time the channel opens. Keep it out of logs. |

Check the peer runs as your user before sending the token. The host accepts four connections
at once. Within five seconds of connecting, send this line with the file's token:

```json
{"id":1,"op":"hello","token":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","protocol":1,"client":"achart-dev 0.3.0"}
```

The `ok` object gives `protocol`, `app`, `engine` and `ops`, the operations this host implements.
Check `ops` before calling an operation and ignore unfamiliar fields. A listed operation
can still return `unsupported` if the app lacks a feature it needs. For example,
`render.chart` needs an app that exposes chart windows.
Adding an operation, optional argument, answer field or error kind keeps the protocol version.
Removing or renaming an operation or changing a field's meaning raises it. The host speaks
one version. A malformed hello or version mismatch gets `bad-request`, a wrong token gets
`refused`, and the host closes the connection in either case.

## Requests and answers

Send one compact UTF-8 JSON object per line, ending with a newline. Excluding the newline,
the host reads up to 1 MiB per request and the Rust client reads up to 16 MiB per answer.
The host answers in order, repeating the unsigned 64-bit `id` you chose:

```json
{"id":2,"op":"plugins.reload","args":{"plugin":"ind.nope"}}
{"id":2,"error":{"kind":"not-found","message":"no plugin ind.nope is linked"}}
```

On success the answer has `ok` in place of `error`. The entries below describe the fields
inside `ok`. A top-level `step` there is the last step's time in nanoseconds since the Unix
epoch, or `null` until the first step after opening. Node ids are nonnegative integers.

Every operation accepts an optional `args` object. A non-object, missing required argument,
wrong type or out-of-range count gets `bad-request`. A request the host can't parse gets
`bad-request` with id 0. A second hello gets `bad-request`. An unknown name gets `unknown-op`.
Show the error's `message` even for a `kind` you don't know. The entries list further errors.

For `logs.read` and single-node `usage.read`, start without a cursor. On the next request
send the returned `session` string and pass `next` as `after` (exclusive, default 0).
A page starts with the oldest retained entries after that number. A different session or
a cursor beyond the newest entry restarts the read with `reset:true`. The count `dropped`
tells how many entries expired before you could read them. Both histories keep 1,000 entries
(log lines across plugins, updates per node). An optional integer `limit` must be 0 to 1,000.

### `app.info`

```json
{"id":3,"op":"app.info"}
```

No arguments. Returns `step`, `app`, `engine`, the dev folder path `folder` and `windows`.
Each window has a numeric `key`, a `title` and arrays of chart ids (`charts`) and panel node
ids (`panels`). Both arrays are empty when the app supplies no layout. No further errors.

### `commands.list`

```json
{"id":4,"op":"commands.list"}
```

No arguments. Returns `commands`, each with the plugin id `plugin`, command `id`, `title`
and booleans `toggle` and `parameters` (has a parameter schema). The list omits app and
shell commands, commands marked sensitive and all commands of sensitive plugins. A plugin
is sensitive if it asks for orders (paper or live) or secrets, even if the user denies them.
No further errors.

### `commands.run`

```json
{"id":5,"op":"commands.run","args":{"plugin":"dev.lines","command":"set-width","arguments":{"width":2}}}
```

Pass the string ids `plugin` and `command` from `commands.list`. Optional `arguments` maps
parameter names to booleans, numbers or strings. Returns `plugin` and `command` when the bus
accepts the invocation. A node may still fail to receive it. A missing plugin or command gets
`not-found`, a shell or sensitive plugin or sensitive command gets `refused`, and a bus
error such as a schema mismatch gets `failed`.

### `graph.hash`

```json
{"id":6,"op":"graph.hash","args":{"nodes":[3,7]}}
```

Pass an optional array of node ids `nodes` or omit it for all nodes. Returns `step` and
`nodes`, sorted by `id` without duplicates. Each entry has `id` and `hash`, the node's
output hash as 16 lowercase hex digits. Any missing node fails the request with `not-found`.

### `graph.nodes`

```json
{"id":7,"op":"graph.nodes"}
```

No arguments. Returns `step` and `nodes` sorted by `id`. Each entry has `id`, `kind`,
`plugin` (loaded plugin id or `null`), `owner` (`{"chart":1}`, `{"window":2}`, `{"node":3}` or `null`),
`settings` and `inputs`. Each input names its destination `port`, source node `from`,
`from_port` and `edge` (`forward`, `feedback`, or `view` for what the app shows in a panel). No further errors.

Sensitive plugins show `null` for settings. Otherwise settings map names to values, or
`{"undecodable":true}` if decoding failed. Free text and unknown strings appear as byte lengths such
as `{"length":12}` unless the channel linked the plugin and the node was added while it ran. A node
that came with a workspace opened since shows lengths, your own too, and so does a copy of such a
node. Choices, colours, line styles and columns keep their values.

### `logs.read`

```json
{"id":8,"op":"logs.read","args":{"plugin":"ind.sma","node":3,"after":40,"limit":20}}
```

Optional filters `plugin` (string id) and `node` combine. The default limit is 200.
Returns `step`, `session`, `reset`, `next`, `dropped` and `lines`. Each line has a number
`n`, `level` (`trace`, `debug`, `info`, `warn` or `error`), `message`, `plugin`, `author`,
and nullable `trial`, `step`, `written_at`, `node` and `feed`. `author` is `plugin` for the
plugin's own words and `host` for a line the host wrote about it, such as `Stopped: ran too long`.
`step` is the time of the step that wrote the line and `written_at` the wall clock's time, both in
nanoseconds since the Unix epoch. `trial` is `null` for a line of an instance in use. Otherwise it
says what the instance ran for: `start` before it is in place, `new-build` for a reload that isn't
done, or `check`. `feed` is the number of the price feed that wrote the line, which has no `node`.
The cursor advances past skipped lines too.

The host includes lines from linked plugins and loaded non-sensitive plugins. Naming an
unlinked sensitive plugin gets `refused`. Naming an unknown plugin gets `not-found`, and so does
one of the app's that isn't loaded.

### `plugins.list`

```json
{"id":9,"op":"plugins.list"}
```

No arguments. Returns `plugins` sorted by `id`. Each entry has `id`, `linked` (boolean),
`path` (source path or `null`) and `state`: `"compiling"`, `"waiting-for-user"`, `"loaded"`,
`"unloaded"` or an object such as `{"failed":"the user refused the plugin"}`. A pending
first install shows `linked:true` even though reload and unload must wait for a decision.

Loaded entries also have `version`, `roles`, `sensitive`, permission arrays `asked` and `granted`
(for example `["storage",{"net":["example.org"]}]`), `last_error` (string or `null`) and
`unbuilt_nodes`, the count of the plugin's nodes that didn't start (`null` for a plugin that isn't
linked). A failed reload can leave the old module `"loaded"` with the reason in `last_error`. No
further errors.

### `plugins.load`

```json
{"id":10,"op":"plugins.load","args":{"path":"/tmp/ind.sma.wasm","upgrade_nodes":false}}
```

Pass the absolute `path` of a Wasm plugin. A relative path gets `bad-request`. The host links the
manifest id to that path and installs under `plugins` in the dev folder. `upgrade_nodes` is `false`
unless you send it. It returns `plugin`, `state` (`"compiling"` or `"waiting-for-user"`) and the
count `unbuilt_nodes`, described under [Upgrades](#upgrades). Check `plugins.list` for the outcome.
Only the user can answer a prompt. A plugin asking for nothing skips the prompt, as does a
non-sensitive plugin with a previous approval and no new requests.

An id of the app's gets `refused`: one that the app has loaded or begun to load since it started,
also if it isn't loaded now. Give your plugin another id, or uninstall the app's and start the app
again.

Load, reload and unload also get `refused` if the folder of the installs or of the stores, or the
plugin's folder in it, is a link or a file, or if the file of a store is a link. An open permission
prompt gets `busy`. File, installation or startup errors get `failed`.

#### Upgrades

A build with a newer settings version changes the settings of the plugin's nodes, for good and
outside the undo history. If the open workspace had nodes, settings or undo steps of the plugin as
it was opened, the host doesn't do that by itself. `plugins.load` then loads the plugin and leaves
the older nodes unbuilt, as they are. `unbuilt_nodes` says how many there are. `plugins.reload` gets
`refused`, and the old build runs on. Send `"upgrade_nodes":true` with either to upgrade them, best
on a copy of the workspace. If the workspace had nothing of the plugin, its nodes are those added
since, and they are upgraded without it.

A workspace opened while your plugin runs isn't upgraded either. Unload the plugin, and load it
again with `"upgrade_nodes":true`.

#### Settings

Whatever your plugin gets as settings, a tool can read in its log. That includes what the user typed
for a plugin with the same id in an earlier run, if the app doesn't have that plugin any more: the
settings of nodes in the workspace, what the workspace, its windows and its charts set for that
plugin, and the saved defaults. A new node starts with the last two, and `graph.nodes` shows them.
To avoid it, keep the channel closed, or remove those nodes, settings and defaults first.

#### Stores

A linked plugin has its stores in the dev folder, `stores` for its nodes and `catalogs` for its
catalog and quotes. They stay when the channel closes, and differ from an installed plugin's:

- All workspaces share them. If nodes in two workspaces use the same keys, your plugin has to tell
  them apart. Two nodes that are there at the same time can
  [claim a name](adr/0021-storage-host-calls.md), as in one workspace.
- A copy of a workspace doesn't have them.
- Once the plugin is installed in the app, it starts with an empty store.

Closing the channel unloads your plugins and keeps their nodes. Load them again next time.

### `plugins.reload`

```json
{"id":11,"op":"plugins.reload","args":{"plugin":"ind.sma"}}
```

Pass the linked `plugin` id as a string, and `upgrade_nodes` as for `plugins.load`. The host rereads
the linked file and answers as `plugins.load` does, under the same prompt rules. The old module
keeps running while the new build compiles. An unlinked id gets `not-found`, an open prompt gets
`busy`, and a changed manifest id or a file, installation or startup error gets `failed`.

A node that the new build can't run, because it has other ports or refuses the settings, stays in
the workspace unbuilt. `unbuilt_nodes` in `plugins.list` counts it. Load a build that fits, and it
runs again.

### `plugins.unload`

```json
{"id":12,"op":"plugins.unload","args":{"plugin":"ind.sma"}}
```

Pass the linked `plugin` id as a string. The host unloads it, forgets the link and removes the dev
install. The plugin's nodes stay in the workspace and run again once you load it again. Returns
`plugin`, the count of those nodes as `kept_nodes`, and `removed_nodes`, which is always 0 (older
hosts removed them). An unlinked id gets `not-found`. A loaded plugin
asking for orders gets `refused`: remove it in the window. A pending permission prompt for
the plugin gets `busy` and stays open. An unload or removal error gets `failed`.

### `record.start`

```json
{"id":14,"op":"record.start","args":{"node":3}}
```

Pass a numeric `node`. Returns `step` and `node`. Only one recording can run at a time
across clients. A second start gets `busy`. An absent plugin node gets `not-found`.
Replacing a node, including on reload, or closing the channel discards its recording.

A manifest asking for orders or secrets gets `refused`, even without grants. So does a node whose
free text `graph.nodes` hides. A licence that forbids export gets `licence`. Each opening allows 64
files and 64 MiB in total. Exceeding either limit gets `failed`.

### `record.list`

```json
{"id":15,"op":"record.list"}
```

No arguments. Returns `step` and `nodes`, the active node ids. No further errors.

### `record.stop`

```json
{"id":16,"op":"record.stop","args":{"node":3}}
```

Pass the numeric `node` used to start the recording. Returns `step`, `node` and `path`,
a new file the host names in `out/`. Copy it before the next channel opening. Replay it
with the version 1 node replay harness. Store reads carry their key and length instead
of the value.

An absent recording gets `not-found`. A licence that forbids export during capture gets
`licence`. Exceeding the byte limit or failing to write the file gets `failed`. A failed
capture leaves no file. Stop a failed recording before starting another to get its error.

### `render.chart`

```json
{"id":17,"op":"render.chart","args":{"window":1,"chart":3,"width":800,"height":450,"scale":2}}
```

Use a window key and one of its chart ids from `app.info`. This draws the chart alone,
including tools and the legend, even when hidden or minimised. Each omitted dimension
defaults to the chart's last nonempty drawing area in logical pixels. Give both dimensions
as positive whole numbers if the chart has never been drawn. Scale defaults to the window's
scale and must be positive, finite and normal. The host rounds each scaled side to the
nearest device pixel. Zero pixels, more than 67,108,864 pixels or a side beyond the GPU's
texture limit get `bad-request`.

The answer gives the PNG's `path` under `out/`, physical `width` and `height` (1600 and 900
above), `scale`, `step` and `nodes` as in `graph.hash`, once per node whose output feeds a
series placed on the chart. Copy the file before the channel reopens.

An app without chart windows gets `unsupported`; an unknown window or chart gets
`not-found`. A missing input dataset or a licence forbidding export gets `licence`.
Only one render runs at a time across connections (`busy`). A GPU or file error gets
`failed`.

### `usage.read`

```json
{"id":13,"op":"usage.read","args":{"node":3,"limit":10}}
```

Omit `node` to get `step` and `nodes`, each with `node` and its `newest` update or `null`.
This form ignores paging arguments. Pass a metered `node` id to get `step`, `node`,
`session`, `reset`, `next`, `dropped` and an array of updates in `usage`. The default limit
is 1,000. A nonzero cursor before the node's starting cursor also resets the read.
An id with no metered history gets `not-found`.

Each update has a number `n`, its `step` time, the plugin's `fuel` and elapsed wall-clock
`ticks` in the meter's units. Either measurement can be `null` when unavailable.

[client]: https://github.com/TJKDev1/achartengine/blob/main/crates/achart-dev-channel/src/lib.rs
