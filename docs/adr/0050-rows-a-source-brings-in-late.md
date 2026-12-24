# 0050: Rows a source brings in late carry history

- Status: accepted
- Date: 2026-12-10
- Issue: #220
- Amends: [ADR 0047](0047-history-a-source-fetches-and-untimed-feedback.md)

## Context

ADR 0047 dates a source's appends by the time of the step in which it last started over: rows
dated then or before carry history. A source that loses its connection and, once it's back,
appends the bars it missed without starting over gets past that rule. The bars are dated after
the start, so they arrive as live rows, a strategy behind the source appends an order on each,
and an armed gate passes every one. ADR 0047 listed this case as trusted and asked sources to
start over after a reconnect, which nothing enforces.

The graph can't tell such bars from live ones by their keys: the first missed bar follows the
last one the source sent, as a new bar does. What differs is when they arrive. A live bar dated
when it opens arrives within one bar's length of that time, plus the feed's delay; a missed bar
arrives after it closed. The host passes each step its time, `step(now)`, from its own clock in
a live session, and the journal records it (DESIGN §7), so the step's time is the time the rows
arrived and a replay sees the same one. `achart-core` reads no clock of its own.

The sources in this repository are `RandomWalk`, which dates each bar at the step's time, and
`CsvBars`, which only resets. A plugin source is a compute plugin with no inputs that reads its
feed over WebSocket, server-sent event or HTTP host calls ([ADR 0014](0014-host-calls.md),
[ADR 0022](0022-http-host-calls.md), [ADR 0024](0024-websocket-connections.md)). It can notice a
gap in several ways: a connection ends, a poll fails, or the stream goes quiet. None of these
reaches the graph.

## Options

1. **Make sources start over on reconnect, and have the host restart the sources it manages
   when a connection ends.** ADR 0047's rule then covers the backfill. The host sees only the
   connections it holds, so a source that polls over HTTP and gets the missed bars in its next
   answer, or one that notices a quiet stream and fetches the gap, gets past it. Restarting
   rebuilds the node and everything after it, which a short drop doesn't need.
2. **Date a source's rows by when they arrive.** A row dated more than a window before the
   step's time arrived late and carries history. The source declares the window, since only it
   knows how long its rows stay open and how late its feed is. This holds however the source
   found the gap.
3. **A marker on each backfill append, and appends after a gap untrusted.** The source has to
   mark the backfill correctly, which is the trust ADR 0037 and 0044 turned down. Telling a gap
   apart needs the bar length too, so the graph would need the source's window anyway.
4. **A window inferred from the data**, such as the spacing of the last rows. Ticks a few
   milliseconds apart over a feed 50 ms behind would be muted on every row, and a gap in a
   market's hours widens the window to let a backfill through.

## Decision

Option 2.

**The window.** `Node::live_window` gives, in nanoseconds, how long before the step's time a row
the node brings in can be dated and still count as live. The graph reads it once, when the node
is added, with its ports, and an undo or restart checks that a rebuilt node gives the same.
Only a node with no inputs is held to it, or one while none of its inputs has a dataset
([ADR 0105](0105-orders-placed-by-hand.md)). The default is 0: a source that declares nothing has
only rows dated at or after the step's time pass, which `RandomWalk` meets. A source whose rows
are dated earlier, such as bars dated when they open, has to declare a window of at least the
bar's length, plus how late its feed delivers and how long the host waits between steps. The
default mutes such a source until it does, which loses live rows and never passes history.

**The rule.** An append, an update of the last row or a revise from a source whose first new
row is dated before `now - live_window` carries history of the source's own, as ADR 0044 has it:
the output keeps no live rows, appends go on as revises, and the nodes behind it send their
appends on as revises. Only the first new row is read, since the key keeps the rest after it. An
update of the last row counts too, since a source that reconnects can send the final values of
a bar that closed long ago, and a strategy that acts on it would order on stale prices. A reset
carries history anyway. ADR 0047's rule still holds beside this one.

**Every port.** Once one change the source returns in an update brings a late row, every change
it returns in that update carries history, on every port. A backfill on one port can come with
rows of the same gap on another that are dated inside the window.

**Determinism.** The rule compares the rows with the step's time, which the journal records, and
the window, which the node gives from its settings. A replay rebuilds the node from its
description, gets the same window, and steps at the recorded times, so it holds back the same
rows.

**What the window costs.** A late row in the window still passes: with a window of one bar plus
the feed's delay, a source that misses one bar and reconnects within the delay after it closed
appends that bar as live. It closed less than the delay ago, so an order on it is one a strategy
deciding at a bar's close makes anyway.

## Consequences

A strategy behind a source that reconnects and appends what it missed sends no orders on those
bars, however the source found the gap, and sends them on the bars after. A source with a
forming bar has to declare its window, or every update of that bar carries history.

The host has to step with its clock's time in a live session. The window is measured against
that time, so a host clock behind the feed's widens it by the difference, and a host that steps
at a constant time turns the rule off. The journal and replay are unchanged.

`Metered` passes the window on from the node it wraps, as it does `journaled`.

The plugin ABI doesn't carry the window yet, so a plugin source has the default of 0 and only
its rows dated at or after the step's time are live. That mutes a plugin source of bars dated
when they open until #224 adds the window to the ABI. The window is the plugin's word for how
late its rows can be: a window of `u64::MAX` turns the rule off, so #224 has to decide whether
the host caps a plugin's window or asks the user.

Three cases still get past the rule and are trusted as before. The first is a node with inputs
that fetches rows over a host call and appends them, such as a plugin driven by a timer source
that loads the bars since its last one, or a source split into a stub with no inputs and a
fetcher behind it. It is held to its inputs' history (ADR 0044), not to the time its rows
arrive, because holding every node to a window would mute a broker's fills, which arrive dated
at the exchange's time, unless every broker declared one too.

The second is a source whose rows are keyed by something other than a time, or have no key,
since there is nothing to compare with the step's time. No source does that today, as ADR 0047
says. The third is a source that declares a window wider than its rows need.

`graph/feedback_live_tests.rs` runs a source that drops its connection and appends the bars it
missed into a strategy and a gated broker, shows that the default window holds back bars dated
before their step and that a window of `u64::MAX` holds back none, and replays the journal of a
session with a reconnect. `graph/undo_tests.rs` shows an undo refusing a node rebuilt with
another window. `graph/live_tests.rs`
covers each kind of change, the window's bound, and a late row on one port of a source holding
back its other port.
