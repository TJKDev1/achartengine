# 0047: History a source fetches late, and feedback edges keyed by time

- Status: accepted, amended by [ADR 0050](0050-rows-a-source-brings-in-late.md) (a source's rows dated more than its live window before the step carry history, so a backfill after a reconnect does too)
- Date: 2026-12-10
- Issue: #215, #216
- Amends: [ADR 0044](0044-live-rows-after-a-revise.md), [ADR 0042](0042-feedback-edges.md)

## Context

ADR 0044 tells history from live rows by how they arrive: a reset, a revise that doesn't keep
the live rows, anything a node sends after either, and an append dated at or before the last row
that came as history on the node's inputs. Two gaps were left in it, and both can bring
historical orders to an armed live broker as an append.

**A source that fetches its history (#215).** A source has no inputs, so nothing dates its
appends, and they are always live. DESIGN §6.3 asks a source to send older rows as a revise,
but nothing enforces it. A source plugin that loads its bars over a host call
([ADR 0014](0014-host-calls.md)) answers its first update with an empty reset, since the call
hasn't finished, and the natural thing to do when the bars arrive is to append them. A strategy
behind it with no orders yet appends an order on each of them, and an armed gate with no time
seen passes them all. ADR 0037 and 0044 excused a node that releases rows late because "a
plugin with `orders: live` is trusted with its orders anyway", but a data source isn't granted
`orders: live`.

**Feedback edges from outputs not keyed by time (#216).** Over a feedback edge only history of
the node's own making counts (ADR 0044), and an append counts as its own only through the date
check. A broker whose fills are keyed by a sequence number can append fills worked out from
history on its inputs, and nothing dates them, so they go round the loop as live rows.

Looking at the date check for #216 showed a third gap. The bound was one key, the latest of the
inputs' history ends. Keys of different types can't be compared, so with one input keyed by
time and another by a number, the bound could come out as the number and the time check was
lost.

## Options

For a source:

1. **Date a source's appends by when it started over.** The graph records the time of the
   step in which each node last started over. A source's append whose first row is dated then
   or before carries history, as an append dated in the inputs' history does for a node with
   inputs. The rows were history when the source started, whenever they arrive.
2. **Count a source's first non-empty change after an empty reset as history.** No clock is
   needed, but a source that fetches in pages, oldest first, appends its second page as live
   rows.
3. **Document the contract** (history after starting over goes in a reset or a revise, even
   when it arrives later) **and give the SDK a helper.** The graph still trusts every source.
4. **Have the gate drop orders dated well before the step's `now`.** "Well before" needs a
   bound for each timeframe, and the gate doesn't know the timeframe.

For a feedback edge:

1. **Refuse a feedback edge from an output whose declared key isn't a timestamp**, with a
   `ConnectError`, as ADR 0042 refuses an output that can't describe an empty dataset.
2. **Compare keys of any ordered type.** The check already compares `f64`, `i64` and
   timestamp keys, each with its own type. The gap is an output keyed by another type than its
   node's inputs, and ordering a sequence number against a time means nothing.

## Decision

Option 1 for both: date a source's appends by the time it started over, and refuse a
feedback edge from an output not keyed by time.

**A source's start time.** The graph records, for each node, the time of the step in which it
last started over: when it was new, replaced, restarted, rebuilt on load, or retried after a
failure. For a node with no inputs that time is the bound of its history. An append whose first
row is dated at or before it carries history of the source's own, with the rest of that
update's changes, as ADR 0044's append check has it. A bar dated exactly at the start time
counts as history, since a fetch made then can return it.

The bound compares the logical clock with the rows' keys. Both are `Timestamp`s in nanoseconds
since the Unix epoch, and a live source dates its rows by the time they happen, as
`RandomWalk` dates each bar at the step's time. A replay gives each step its recorded time, so
it records the same start times and holds back the same rows. Only the start time is used, not
the time of the source's last update: a bar the exchange dates a little before the host's clock
would otherwise be muted on every bar instead of once.

Option 2 fails a paged fetch, and option 3 trusts every source, which ADR 0037 turned down for
nodes in general. Option 4 needs a timeframe the gate doesn't have.

**Feedback edges keyed by time.** `Graph::connect_feedback` refuses an output whose declared key
isn't a timestamp with `ConnectError::NotKeyedByTime`. The declared schema is what a feedback
edge hands on (ADR 0042), and it's fixed when the node is added, so the check holds for as long
as the edge does. A load or an undo that makes such an edge reports the refusal as for any other
connection.

**Every bound counts.** The append check holds an append to the bound of each input, not one
latest bound: the append carries history if any bound of its key's type is at or after its first
row.

## Consequences

A strategy behind a source that fetches its history and appends it sends no orders on those
bars, and sends them on the bars after. The graph keeps one more `Option<Timestamp>` per node
for it.

A source still has to date its rows by real time for the check to work, at the time each bar
opens. One that dates a bar at its close, or whose clock lags the host's, has its first live
bars dated at or before the step it started on, and they count as history too: the error mutes
rows and never passes history. A source whose rows are keyed by something else, or with no key,
has nothing to compare with, and its appends stay live as before; no source does that today. A
source that runs through a long reconnect without starting over and appends the bars it missed
sends them as live rows, since they are dated after it started; it should start over after a
reconnect. (ADR 0050 holds such bars back: a source's rows dated more than its live window
before the step carry history.) A source that simulates a feed from old data by appending it,
without starting over, now has its appends treated as history, as bar replay's are.

The bound applies only to nodes with no inputs, and since [ADR 0105](0105-orders-placed-by-hand.md)
to a node that started over while none of its inputs had a dataset. Any other node is held to its
inputs' history, and holding it to its own start time too would mute the order a strategy added during a
session places on the bar forming when it started, which ADR 0044 keeps live. A node with inputs
that keeps rows back and releases them as an append is still trusted, as ADR 0044 says.

A plugin whose fills or other outputs fed back are keyed by a sequence number has to key them by
time. No built-in broker or strategy has such an output. `ConnectError` has a new variant.

`graph/feedback_live_tests.rs` shows the source's bound for a source that appends two pages and
then live bars, for a restart of the source, after which the same rows hold back again, and for
a replay. A test in `graph/feedback_tests.rs` shows a feedback edge from a sequence-keyed output
refused, and `graph/live_tests.rs` checks the bounds by key type.
