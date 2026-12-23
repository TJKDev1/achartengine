# 0036: The host asks a source for older rows with a journaled edit

- Status: accepted, amended by [ADR 0054](0054-source-plugins-cache-older-rows.md) (every Update request carries the request, since there is no source role), and by [ADR 0100](0100-when-the-desktop-asks-for-older-rows.md) (the desktop asks for a number of rows, and may ask again at the same first row)
- Date: 2026-12-09
- Issue: #123

## Context

When the user scrolls a chart to the start of its data, the source should load older rows, and
the chart should keep its place (#123). DESIGN §4.1 said that whatever the viewport makes the app
do to the graph is a host edit and is journaled, but not which edit. A wake (§6.3) carries
nothing, so a woken source can't tell a request for older rows from new live data, and it can't
tell how far back the user went.

Older rows reach the nodes downstream as a revise of rows `0..0` (§6.3), which every change
already allows, so the protocol needs no new message. The viewport is a range of keys, so it
keeps its place without being told: the rows it shows keep their times.

## Options

1. **A host edit with a time.** `Graph::load_older(node, from)` wakes the node and journals
   `HostEdit::LoadOlder { node, from }`. The node reads `from` from `Context::load_older` in its
   next update, and answers with a revise at row 0, or nothing. Requests before the node updates
   merge into the earliest time.
2. **A wake plus a message through the host services.** The app tells the plugin through its
   `NodeLink`, as I/O results arrive. It works only for plugins, the journal would have to record
   the message separately, and a native source couldn't use it.
3. **An input port carrying the viewport.** The source gets the visible range as a dataset from
   a node the app feeds. Every source would need the port and the app a node per chart, and a
   pan would change graph output, which the viewport must not (§4.1).

## Decision

Option 1. It is one edit beside `wake`, and it works for native and plugin sources alike. A
replay repeats it like any other edit, so a source that isn't journaled loads the same rows
again. A request leaves nothing to undo, like a wake.

The request is a time, because the viewport is a range of times: `Viewport::older_rows_wanted`
gives its start when that is before the first row. The source decides how much to load from
there. A request for more than the feed has is answered with what it has; a source that can't
load older rows ignores it. A source sees a request once, in its next update; if it is starting
over then, it puts the older rows at the start of its reset.

The app asks once per first row: `older_rows_wanted` takes the time of the first row when the
app last asked, and gives `None` while the first row is still that one. Without this, a view
left of a source with nothing older would add a journaled request every frame. The graph can't
filter these itself, since it doesn't know whether a source answered.

When sources run as plugins, the Update request gains an optional `load_older` time and the SDK
passes it to the node's `Context`. Plugins export only `compute` and `sink` so far (§6.1), so
this change adds no ABI field; the field comes with the source role, together with caching the
loaded rows in the plugin's storage (#191).

## Consequences

The journal format gains a variant, so a journal with it can't be read by an engine older than
this change.

Every node must handle a revise at row 0. The bundled ones do, with tests. A node whose output
is empty when the older rows arrive sends them on as an append, and the graph passes that on as
a revise, so an alert sink or an armed live broker doesn't treat them as new (#192,
[ADR 0037](0037-history-never-arrives-as-an-append.md)).

A crosshair counts rows, so the app builds it again after the rows move.
