# 0100: When the desktop asks a source for older rows

- Status: accepted
- Date: 2026-12-22
- Issue: #852
- Amends: [ADR 0036](0036-load-older-rows.md)

## Context

`Graph::load_older` asks a source for the rows before its first one
([ADR 0036](0036-load-older-rows.md)), and plugin sources can answer it
([ADR 0054](0054-source-plugins-cache-older-rows.md)). The desktop never calls it, so a pan to the
left ends at the first bar the source loaded.

ADR 0036 says the app asks from the time the chart starts at, once per first row, and
`Viewport::older_rows_wanted` works that out. The lite web build uses it to tell the page, which
then fetches as many bars as it likes. On the desktop the time goes to the source, and that rule
fails in two ways:

- A pan of one pixel past the first bar asks for a fraction of a bar. The source has none in that
  time, its first row stays, and it is never asked again.
- The first bar a source loads is often the first of a trading day, with no bars for hours, or a
  weekend, before it. A request for the time just before it finds nothing, and the source is never
  asked again.

A source gives no sign that it has no more rows. It can ignore the request, as
`CsvBars` does, or answer steps later.

Rows at the front also cost more than rows at the end. An indicator plugin works its whole output
out again in one update, on the fuel of one request (100,000,000 in the desktop host). The bundled
SMA over 200 bars takes about 25,000,000 for 10,000 rows, so it runs out at about 40,000. A plugin
that runs out stops until the user restarts it, and then runs out again. So does an indicator that
the user adds to a chart that already has too many rows.

## Options

How far back to ask:

1. **From the time the chart starts at**, as the web build does.
2. **For a number of rows**, by the average time between the rows the source holds.

When a request brought nothing:

1. **Never ask again** at that first row.
2. **Ask for twice the time**, up to a limit.
3. **Have the source say it has no more.** This needs a new field in the ABI and a rebuild of every
   source plugin.

How to protect the plugins a source feeds:

1. **A cap on rows alone.** It doesn't help an indicator with a long period, such as an SMA over
   1,000 bars, which runs out at about 13,000 rows.
2. **A cap, and a limit from the fuel each plugin used.**
3. **More fuel for an update that brings older rows.** The plugin would hold the event loop for
   longer on each request.

## Decision

The host asks for a number of rows, asks for twice the time when a request brings nothing, and
limits requests by both a cap on rows and the fuel each plugin used.

**Who asks.** `Windows::load_older_rows` looks at every chart in every window. For a chart that
shows times before the first row of a source that one of its series reads from, it asks that
source. It follows every forward connection up from the series' inputs, so a chart of a transform
with two inputs asks both sources. `Windows::receive` runs it. An app calls that after each step and
each input already, so a chart that starts wider than its rows loads more without a pan. A chart
that shows every row asks for nothing. One that follows its newest rows at a bar width (ADR 0066)
asks from the time its plot starts at, which it knows from its latest draw. Until its source has the
two rows that measure a bar, it shows every row and asks for nothing.

Charts that share a source share its requests, whichever window they are in. Charts in a link group
follow each other's crosshair and symbol and not their range, so linked charts on different sources
load on their own.

**How far back.** The first request is for the time that 1,000 rows before the source's first row
would take, at the usual gap between the rows it holds. A chart further left than that gets request
after request, each after the rows of the one before arrived.

The usual gap is the mean gap in the half of the rows, one after another, that took the least time.
The plain mean would count a closed weekend between two days of one-minute bars, and a request for
1,000 rows could bring 40,000. A single weekend always leaves a half without it. The median would
count only the gaps inside bursts of trades, and requests would never get past the pause before a
burst. Half of the rows hold some of those pauses, unless one burst holds more than half of the rows.
So the host has a second, wide gap for when the first finds nothing: the mean without the longest
twentieth of the gaps. One gap alone says nothing, since it may be a weekend.

A source answers with every row between the requested time and its first row. A longer request covers
the earlier one's time again, and could bring all of its rows at once. So the host first
asks for no longer than the source's remaining room would fill at the usual gap. Only if that brings
nothing does it go on with 1,000 rows at the wide gap, up to the room there is.

After an answer of 100 to 1,000 rows the next request keeps its length, so a market that closes each
night costs a wait on the first night only. A fuller answer halves it, and a smaller one doubles it.

A request goes to a node, not to one of its outputs, and brings rows on each. The host searches for the
rows of each output that a chart reads and starts before, the longest first. When one has no more, it
goes on with the next. A request that brings rows only on other outputs is followed by a longer one.
Its length comes from the gap of the source's densest output, and the room is counted from its longest
one, whether or not a chart reads them. If the source has trades and bars, and no trades come, the
search goes on with the larger gaps, up to that of the bars. While only trades come, it doesn't, since
their gap still says how many a request brings.

If almost all rows have one time, as a single bar does, they don't say how far apart others are, and neither do
two bars. The first request then goes a 1024th of the way back to the chart's start, and each one
after it four times as far. If other outputs of the source say how far apart their rows are, their
gaps come first. Once more rows say how far apart they are, the host starts again from
1,000 rows.

**One request at a time.** Until a request brings older rows on some output, the host asks again only
once all of these hold:

- the source updated since the request;
- none of its host calls still waits for a result (`NodeLink::awaits_results`);
- 2 seconds have passed, by the times given to `Host::step`. A source waiting out its feed's rate
  limit has no call in flight, so the check above misses it.

**When to stop.** Each request that brings nothing is followed by a longer one. Once a request went as
far back as there is room for at the largest gap, the host takes the output to have no more rows. A
source that only logs a failed fetch looks the same, so if the user moves a chart further left a
minute or more later, the host asks once more.

After a source fails, the host waits until the user moves a chart further left, and at least 2
seconds. The same holds when a source loses the older rows it sent, as one does that starts over with
its newest rows after a failure. Otherwise the host could load the same rows again and again.

The host compares the charts' earliest time with the one at the request, or with a later one if they
have moved right since. A chart's range must have changed too, because a chart that follows its newest
rows can start earlier without the user, as when its window gets wider. Without that rule, rows that
come and go with a failure could make the host ask again and again.

A source that is built again, or with other settings, counts as a new one.

**The cap** is 20,000 rows for each source, `MAX_LOADED_ROWS`. The bundled SMA over 200 bars needs
half its fuel for that many, so the user can add one to a chart they panned far back. It is 80 years
of daily bars, or two weeks of one-minute bars that never stop. A source may send more than it was
asked for, or start with more, and is then asked for none.

**Fuel.** After each step the host notes each plugin node's most expensive update: its fuel, and the
rows in its longest input. Assuming fuel grows in proportion to rows, it works out how many rows
would take three quarters of the plugin's fuel. A source may load only as many rows as every plugin
it feeds can take. If that leaves room for fewer than 100, the host stops asking. A plugin that
failed in its latest update doesn't count, since more rows can't hurt it.

**What already holds:**

- **The view stays where it is.** A viewport is a range of times (ADR 0036).
- **Older rows never count as live.** They arrive as a revise, which carries history through every
  node the source feeds (ADR 0037, ADR 0044), so no alert fires on them and no armed gate passes an
  order. A bar that a source appends in the same update as older rows counts as history too (ADR
  0050), so an alert on that one update of the bar is missed.
- **A replay gets the same rows.** Each request is journaled, so a replay repeats the requests
  without running the rules above.

## Consequences

Panning left works in an app that calls `Windows::receive`, without a change to the app. An app that
calls `receive_deferred` adds a call to `load_older_rows`. No ABI changes, and a source that ignores
requests gets about six before the host stops, or a few more if its gaps differ a lot. A request also wakes the source, so one that adds a row
on each update, as `RandomWalk` does, may add one early.

How far back a chart goes depends on its indicators. The estimate can be too low for one whose
period is longer than the rows it has seen, since its cost jumps once its first window is full. Such
a plugin can still run out of fuel when rows arrive, and so can one with a very long period that the
user adds to a chart with many rows. Making indicators cheaper to work out again would raise these
limits, and then the cap could go up. For one that works in pieces with `Context::update_again`, the
fuel of one update doesn't grow with the rows, so its limit is lower than it needs to be.

A gap longer than the time the room allows ends the search. With bars a second apart, 20,000 rows
are five and a half hours, so a chart of a market that closes overnight stops at the day's open
unless the source looks further back itself. The closer a source is to the cap, the shorter its
longest request, so the search can end at a weekend that an earlier request would have crossed. The
same goes for a source that holds little more than one burst of trades, whose rows say nothing of the
pause before it.

A source that always has a request open, such as one that polls its feed by HTTP and has the server
hold each answer back, never looks done. It gets one request until its first row moves.

A request asks the whole source for a time, so a source with bars far back and only recent trades gets
one for the bars that also covers all the time before the trades. Its trades can then go far past the
cap, unless the source limits what it sends. Asking one output alone would need a new field in the
request, which plugins would have to read.

The rows a request brings are an estimate. A source whose older rows are closer together than its
newest ones sends more than the host counted on. So does one that starts with one or two rows, and one
whose rows get dense again past a pause that only the wide gap crosses.

The rows stay in memory until the source starts over. Dropping rows a chart no longer shows would
need the source to load them again on the way back.
