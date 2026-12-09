# 0028: Bar replay is a node that passes on rows as the clock reaches them

- Status: accepted, amended by [ADR 0037](0037-history-never-arrives-as-an-append.md)
- Date: 2026-12-04
- Issue: #23

## Context

Bar replay lets the user go back to a time in the past and step forward from there one bar at
a time, with the chart, the indicators and a strategy seeing only the bars up to that point.
DESIGN §7 said bar replay and backtests use the same mechanism, and T12 (§10) has to prove the
logical clock and the journal with a replay of T1 to T8, but nothing said what bar replay is in
the engine.

A source sends its history all at once: `CsvBars` resets its output to every bar it read. The
nodes downstream must not see a bar before the clock reaches it, or a strategy trades on bars
that haven't happened yet in the replay.

## Options

1. **A node between the source and the rest of the graph.** It passes on the rows whose time
   is at or before the step's time. The host picks a start time, then steps the clock from bar
   to bar, faster or slower as the user plays the replay, and wakes the node each step. A
   replay is then an ordinary graph run: the journal records the wakes, and a replay of the
   journal repeats it.
2. **Stepping through a journal.** Play a recorded session back one step at a time, and seek
   by replaying from the start. It plays back only what a session recorded, so the user can't
   go back to a time before the session began.
3. **Sources that replay themselves.** Each source takes a start time and sends its bars as
   the clock passes them. Every source would need the same logic, plugin sources included.

## Decision

Option 1. It needs nothing new in the core and works with any source, so the replay shows the
user's own data as it would have arrived. Option 2 is a different feature, and an app can
build it on `Graph::replay` without engine changes if it is wanted.

The node is `BarReplay` in `achart-transforms`. It passes on every column of its input with its
metadata, and declares the columns it is given until a node can derive its output schema from
its input (#70). It sends the rows the clock reaches as it moves forward and a revise when it
moves back, so the nodes downstream update incrementally either way, and a seek back gives the
outputs the earlier time had. ADR 0037 makes the rows it reaches a revise at the end rather than
an append, since they are history: they fire no alert and pass no live broker's gate.

The node updates only when the host wakes it, like any node whose inputs haven't changed. The
alternative, a node that asks to update in every step, would add a rule to the scheduler for
one node, and the host already knows when it moves the clock.

## Consequences

T12's test, in `achart-trading`, replays CSV bars through the node into the nodes of T1 to T8.
It shows that the nodes downstream need no changes for replay, and that stepping, seeking back
and a replay of the journal all agree with a run on every bar at once.

The host has to wake the node whenever it moves the clock, or it doesn't update. A replay of a
journal repeats the recorded wakes, so the host's mistakes repeat too.

A step to a bar's time shows the whole bar, close included. Replay inside a bar, from a finer
period, would need the finer bars as the source.

`Dataset::copy_rows` is now public, so nodes outside the core can pass on a run of rows.
