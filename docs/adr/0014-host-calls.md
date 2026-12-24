# 0014: Host calls, their answers, and the results of I/O calls

- Status: accepted, amended by [ADR 0063](0063-panel-role-and-achart-ui.md) (a fourth answer form, value, and the text-measure call)
- Date: 2026-12-01
- Issue: #108

## Context

A plugin calls the host through its one import, `achart::host_call(ptr, len) -> u64`
([ADR 0001](0001-plugin-abi.md)). Until now nothing said what the bytes at `ptr` mean or what
the host answers, and every backend's test harness failed the call.

ADR 0001 already settles the shape: a call the host can answer from its own state returns the
answer at once, and a call that needs platform I/O returns a request id at once, with the result
arriving in a later `call` carrying that id. A plugin never waits inside `host_call`, so a
browser backend needs no JSPI or Asyncify ([ADR 0005](0005-split-host-from-runtime.md), Async
I/O).

The first call is `log`: a plugin author needs to see what their plugin is doing, and logging
needs no permission. The I/O calls (network, storage, secrets) need the permission checks of
DESIGN §8, which are #127, so only their envelope is defined here.

## Options

Where an I/O call's result goes:

1. **A field of Update.** The Update request gains `results: [result, ...]`, the results that
   arrived since the plugin's last update. The host wakes the node when a result arrives, and
   the plugin handles it inside the step, with the step's time and random numbers, and can
   change its outputs in the same answer. Every Update carries the field, empty for most
   plugins: one byte.
2. **A Deliver request.** A third request carries one result. The plugin answers with an
   acknowledgement or its changes, so Deliver needs its own response or reuses Changes outside
   a step. The handler runs between steps, where there's no time or generator to give it, and
   the journal would have to record a new kind of event.

Whether the host's answer has a type for "denied":

1. **A string.** `HostResponse::Error(message)` covers every refusal. Simple, and enough for
   `log`, whose refusals no one acts on.
2. **Typed errors**, such as denied, unknown call and too large. A plugin could react to a
   denied permission without parsing text, but the kinds depend on #127.

## Decision

Option 1 for both. The layout, in the crate docs of `achart-abi`:

| Value | Encoding |
|-------|----------|
| Log host call | `[0, level, message: str]`; level `0` error, `1` warn, `2` info, `3` debug, `4` trace |
| Done answer | `[0]` |
| Pending answer | `[1, id]` |
| Error answer | `[2, message: str]` |
| Update request | `[1, now, starting_over, rng, inputs, results: [result, ...]]` |
| Call result, in Update | `[id, 0, value: bin]`, or `[id, 1, message: str]` if the call failed |

Host calls number their tags apart from requests and responses, and so do the answers. Adding
`results` to Update changed the layout, so `ABI_VERSION` is now 4.

- **Untrusted input.** The host reads at most `MAX_HOST_CALL_BYTES` (64 KiB) of a call. A call
  that's longer, lies outside plugin memory, doesn't decode or has an unknown tag gets an Error
  answer, never a panic or a trap. Only failures in the plugin's own `alloc` or `free` (a trap,
  no fuel, no room for the answer) stop the plugin's call, as they do for any request.
- **Buffers.** The host frees the call through the plugin's `free` and places its answer with
  the plugin's `alloc`, which the plugin frees after reading it, as ADR 0001 does for requests.
  A call outside plugin memory is the exception: it can't be a buffer from `alloc`, and `free`
  could trap on it, so the host answers Error without freeing it. The host checks this before
  the size limit, so a call that is also too long isn't freed. An empty call holds no buffer
  wherever it points, so it gets an Error answer and isn't freed either.
- **`log`.** `achart-host`'s `HostServices` answers host calls for one plugin instance, so one
  node. It writes log lines to a `Logs`, which the app keeps a clone of and drains with `take`.
  A `Logs` keeps its newest lines, at most `MAX_LOG_LINES` (1000) of them and `MAX_LOG_BYTES`
  (1 MiB) of messages, and counts the ones it dropped. Lines alone would allow 1000 lines of
  64 KiB, 64 MiB per node. A line longer than 1 MiB on its own is dropped whole. `log` needs no
  permission and answers Done.
- **Log text.** The app may print a line to a terminal or show it in a window, so `Logs`
  replaces control characters (escape, carriage return, newline, NUL) and the bidi embedding,
  override and isolate characters (U+202A to U+202E, U+2066 to U+2069) with U+FFFD. A plugin
  can't move a terminal's cursor, overwrite earlier output or reverse the text after its line.
- **The SDK.** `achart_sdk::host::log(level, message)` encodes the call, makes it and frees the
  answer. It returns nothing: a refused line has no one to tell. Natively, as in a plugin's own
  tests, it does nothing.
- **I/O calls.** An I/O call will answer `Pending { id }`, the request's token, and its result
  arrives in a later Update's `results`. No call does this yet, so the host sends no results
  and the SDK refuses an Update that carries one.

How the SDK routes a result to the plugin by its token was left to #127, where the first I/O call
arrived, and [ADR 0021](0021-storage-host-calls.md) settled it with a token the node polls. The
plan here had been a handler: each I/O function returns a typed token, such as
`Token<StorageValue>`, wrapping the id, and the plugin's node gets each result with its token in
a handler the SDK calls before `update`. There's no async and no executor in the plugin. Writing
that before a call exists would mean guessing its value types.

## Consequences

A plugin author logs with one function call, and the host can show a node's log. An app that
runs plugins must give each node its own `HostServices`, and the wasmtime test harness does:
`plugin_node_with_logs` returns the lines a test plugin wrote.

A node that makes I/O calls depends on the outside world, so it must be journaled
(`Node::journaled`, DESIGN §7). A replay feeds back its recorded outputs and never calls it, so
the results in its Updates needn't be recorded.

The host must wake a node when one of its results arrives, and pass the results in the order it
received them. Each new host call takes the next tag, and adding one doesn't change the layout of
the others. A host built before the call answers it with an Error, so a plugin that relies on a
new call must say so in its manifest or ABI version.

## Open questions

- ~~**Typed errors.**~~ **Resolved** ([ADR 0020](0020-grants-and-typed-refusals.md)): the
  Error answer and a failed result carry a kind from a fixed list beside the message.
- **Logs in native tests.** `log` does nothing natively, so a plugin's native tests can't check
  what it logs. Options: leave it; print to stderr under `std`; or let `ComputePlugin` collect
  the lines. Proposed: let `ComputePlugin` collect them, once a plugin's tests need it.
- **The caps.** 64 KiB a call, and 1000 lines and 1 MiB a node, are guesses. They are
  constants in `achart-host`, so an app can't change them yet. Options: keep them; or make them
  fields of `HostServices`. Proposed: keep them until an app needs others.

## Amendment: who wrote a line, when, and why a plugin stopped (#983)

The plugin manager's details view (#921) shows one plugin's log and why it stopped. A `Logs`
answers both.

**Who.** `LogLine::author` is `Plugin` or `Host`. The host's code sets it where it writes a line,
and nothing a plugin sends does, so a trust screen can show a host line as the app's (ADR 0059).
A plugin that logs the host's words gets a `Plugin` line. A host line must hold no text from the
plugin, not even an error it answered with, or a trap's message, which names its functions. The
host writes such text as a line of its own with `Logs::write_plugin_text`, which counts as the
plugin's. A message is always one line: line and paragraph separators (U+2028 and U+2029) are
replaced as control characters are, or one message could look like two, the second in the host's
words.

**When.** `LogLine::written_at` comes from a clock that the app hands to the log with
`Logs::set_clock`, and `achart-desktop` hands it the wall clock. Two rules stay as they were:
`achart-core` and `achart-host` read no clock, and no plugin, graph or journal sees the time. The
alternative was to pass the time in with each step, as `Host::step` does. Then what a plugin logs
in Init, or while it answers a panel or shell message, would have no time. `step` keeps its
meaning: the step's time, or `None` outside one.

**One plugin's lines.** A `Logs` keeps each plugin's newest lines apart from the others', in
addition to the lines that `take` gives and the numbered history of the developer channel.
`plugin_lines` reads them and takes nothing from another reader. It holds at most 500 lines and
64 KiB of the plugin's messages (`MAX_PLUGIN_LOG_LINES`, `MAX_PLUGIN_LOG_BYTES`), and at most 50
lines and 8 KiB of the host's about it. So a plugin that logs a lot pushes out neither another
one's lines nor what the host says of it. The host forgets the lines when it unloads the plugin,
which bounds the messages by 72 KiB for each loaded plugin.

The history itself keeps one limit for all plugins. A reader of the channel follows it by number
and learns how many lines it missed from the gap before the oldest one kept. With a limit for each
plugin, lines would go missing from the middle, and the gap would no longer say how many.

**Why it stopped.** `Logs::stopped` gives a plugin's `Stopped`: a `StopReason` and the time. The
reason is `RanTooLong` for fuel or a deadline, `OutOfMemory`, or `Crashed`. These count as crashed:

- a call into any instance, or a module's start, that traps or breaks the ABI
- an answer that doesn't decode, from a node, catalog, quotes or palette provider
- a shell's error or wrong answer to a message that the host can't go on without, such as Start

An answer that decodes is no stop, since the call ran to its end. That holds for an error, such as
that of a source whose server is down, and for an answer of the wrong kind. The host does close a
catalog, quotes or palette provider for either, without a stop. A panel, series or tool whose
answer doesn't decode fails that one message and stays in use, so it isn't stopped.

Each instance has a `StopRecord`. A failed call into the instance sets it and writes one host
line, such as `Stopped: ran too long`, and the next call that succeeds clears it. The record goes
with its instance, so a restart or a removal ends the stop too. A plugin counts as stopped while
any of its instances is stopped.

`Logs::stops` lists every instance that is stopped now, with its plugin, its place, the reason and
the time, so that an app can show each one. Trials aren't in it, nor is an instance that the host
gave no place. The app hears of a change through
`Host::take_stops_changed`. The notices the host draws itself, for a failed panel and for a failed
shell, say the reason in its own words, such as `shell.default ran too long`. What the plugin said
as it stopped is only in the log, so a plugin can't put words into a notice.

**A stop kept for a place.** Two kinds of stop would be lost with their instance: that of one that
didn't start, and that of a catalog, quotes or palette provider the host closed because it failed.
The host keeps these for the place that is empty now, a `StopSlot`, and the plugin counts as
stopped until the place is filled or gone:

| Place | Ends when |
|-------|-----------|
| a node that the graph couldn't build, by its id | that node runs, also as one of another plugin, or is neither in the graph nor among the unbuilt nodes |
| a node the user tried to add while the plugin had none | any node of the plugin runs |
| the graph's series of the plugin | one starts, or none is left |
| the shell | any shell takes the place, or the user picks none |
| the catalog, quotes or palette provider | another one of the plugin starts |

The node's id matters because a plugin has many nodes. One that starts says nothing about another
that didn't, in whichever order the graph builds them. Series start without their settings, so if
one can't start, none can, and they share a place. A new module or unloading the plugin forgets
every kept stop, and opening another workspace those of nodes and series. When the app closes a
catalog itself, that changes nothing. A tool that fails to load leaves neither a stop nor a line,
since its plugin isn't loaded.

**Trials.** Some instances aren't the plugin the user runs, or not yet. They run as a `Trial`, and
the plugin doesn't count as stopped for them:

- `Start`: a node or shell that starts for an edit. The host learns whether the edit succeeds only
  after its instances started. A refused edit leaves the graph with its old instances, so their
  failed replacement isn't a stop. If the graph keeps the node as unbuilt, the stop is kept.
- `NewBuild`: a new build that takes the old one's place only if it starts. From then on it is the
  plugin.
- `Check`: for instance, whether a series can draw prices.

The host's line says so, such as `Stopped as it started: crashed`, `The new build stopped: crashed`
or `Stopped in a check: crashed`. `LogLine::trial` marks the plugin's own lines too, because the
host adds no words to a plugin's text.

**Out of memory.** This reason is a best guess. A refused `memory.grow` returns -1 and the plugin
runs on, so the runtime notes the refusal and looks at how the call ends. Rust's collections can't
report a refusal, so they abort with an `unreachable` trap, and that trap becomes
`PluginError::OutOfMemory`. The note is dropped once the plugin gets more memory or calls the
host, which shows that it got by without. A panic ends in the same trap. If the module has
function names, Rust's panic code in the trace tells it apart. Most plugins have none, since the
guide recommends `strip = "symbols"`, and then the refusal decides. A plugin's `alloc` that returns
0 is out of memory if it was refused some in that call, and breaks the ABI otherwise.

The guess is wrong in these cases:

| The plugin | Counts as | Is |
|------------|-----------|----|
| without names handles a refusal, then panics in the same call | out of memory | crashed |
| handles a refusal, then calls `abort` or runs into `unreachable` in the same call | out of memory | crashed |
| with names panics because of the refusal, as `try_reserve(..).unwrap()` does | crashed | out of memory |
| is refused, logs a line or makes another host call, then gives up | crashed | out of memory |
| is refused, gets a smaller piece, then gives up | crashed | out of memory |
