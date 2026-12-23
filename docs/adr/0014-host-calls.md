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

The plugin manager shows one plugin's log and why it stopped (#921). A `Logs` answers both.

**Who.** `LogLine::author` is `Plugin` or `Host`. The host's code sets it where it writes a line,
and nothing a plugin sends does, so a trust screen can show a host line as the app's (ADR 0059).
A plugin that logs the host's words gets a `Plugin` line. A host line must hold no text from the
plugin, not even an error it answered with, or a trap's message, which names its functions. The
host writes such text as a line of its own with `Logs::write_plugin_text`, which counts as the
plugin's.

**When.** `LogLine::written_at` comes from a clock the app gives with `Logs::set_clock`.
`achart-desktop` gives the wall clock. `achart-core` and `achart-host` still read none, no plugin
sees the time, and nothing of the log reaches the graph or its journal. A time passed in with each
step, as `Host::step` has it, would give none to what a plugin logs in Init or a panel or shell
message. `step` keeps its meaning: the step's time, or `None` outside one.

**One plugin's lines.** Beside the lines that `take` gives and the numbered history of the
developer channel, a `Logs` keeps the newest lines of each plugin, at most `MAX_PLUGIN_LOG_LINES`
(500) and `MAX_PLUGIN_LOG_BYTES` (64 KiB) of messages, so one that logs a lot never pushes out
another one's. `plugin_lines` reads them and takes nothing from another reader. Limits per plugin
inside the history would leave its numbers with gaps, and the channel counts dropped lines from
them. The host forgets a plugin's lines when it unloads it, so their messages take at most
64 KiB for each loaded plugin.

**Why it stopped.** `Logs::stopped` gives a plugin's `Stopped`: a `StopReason` and the time.
The reason is `RanTooLong` for fuel or a deadline, `OutOfMemory`, or `Crashed` for everything else
that keeps an instance from running on: a trap, a broken ABI, or an error answer to a message it
can't run without. A node that answers an Update with an error isn't stopped, since the call ran
to its end. Each instance has a `StopRecord`, which the calls into it set with one host line,
`Stopped: ran too long`, and clear once a call succeeds again. The record goes with the instance,
so a restart or a reload clears it too. A plugin with several instances is stopped while any of
them is.

**Out of memory.** A refused `memory.grow` returns -1 and the plugin runs on, so the runtime notes
the refusal and looks at how the call ends. An allocation that can't fail, as Rust's collections
make, then aborts with an `unreachable` trap, and `PluginError::OutOfMemory` replaces that trap.
The note is dropped once the plugin gets more memory, calls the host or returns, each of which
shows that it went on without. A plugin that handles the refusal and panics later in the same
call ends in the same trap. The names of the functions in the trace tell the two apart: Rust's
panic code against its handler for a failed allocation. A plugin built without names has none, and
then counts as out of memory, which is wrong only if it handled a refusal and panicked right
after. Any other trap, such as a division by zero, is never put down to memory. A plugin's
`alloc` that returns 0 is out of memory too.
