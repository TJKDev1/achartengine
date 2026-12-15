# 0038: Drawings live in the graph, and the host drives stateless tools

- Status: accepted, amended for drawing colours (#212) and by [ADR 0066](0066-windows-in-workspace-json.md) (#421: a drawing is on a pane of a chart, and goes with the chart or the pane)
- Date: 2026-12-09
- Issue: #17

## Context

T6 (DESIGN §10) builds a trendline `tool` to prove hit-testing, handles, saved state and undo. Three
things weren't settled. DESIGN §4.1 said drawing state "will join the history as host edits with
inverses when it exists", without saying where the state lives. ADR 0033 left how a `tool`
plugin receives events and returns its shapes to T6. And the workspace format of ADR 0035
(#196) saves each drawing as the kind of its tool and the tool's state as MessagePack bytes,
which it keeps without reading, as it does a node's settings.

A drawing changes no graph output, like the viewport and the panes, which are app state outside
the journal (ADR 0018). Unlike them, users expect a drawing edit to be one step in the same
undo history as their other edits: drawing a line, adding an indicator, then pressing undo twice
should take back both, newest first.

## Options

For where drawings live:

1. **App state with its own undo stack**, like the panes. Two histories, and the app has to
   decide which one an undo walks, which the graph's history exists to spare it (#119).
2. **In the graph, as host edits.** One history and one journal for every edit. The core holds
   state that changes no output, but only as opaque bytes it doesn't read.

For how a tool gets input:

1. **Forward each event to the tool**, which keeps its own selection and drag state. Every tool
   reimplements gestures, selection and undo grouping, and a plugin tool costs an ABI round trip
   per pointer move even when the pointer is nowhere near it.
2. **The host drives stateless tools.** The host hit-tests, selects, and runs the gesture. It
   asks a tool for three things only, each a function of the drawing's state: a new drawing at
   a point, the state with a part dragged, and the commands and hit shapes for a state.

For where the trendline lives: a `tool` plugin needs ABI messages, an SDK export and a host
node for tools, none of which exist; or a native crate whose `Tool` trait has the calls the ABI
will carry, as the series in `achart-series` are native until the SDK can build them.

## Decision

Drawings live in the graph. `Graph::add_drawing`, `set_drawing_state` and `remove_drawing`
are host edits: the journal records `AddDrawing`, `SetDrawing` and `RemoveDrawing`, so a replay
ends with the same drawings, and the history takes them back with their inverses. A
`Drawing` is the tool's kind and its state bytes. The graph gives each drawing a `DrawingId`,
counting up and never reused, so an undone remove puts a drawing back with its id, and the
drawing order, which is id order, comes back with it. `DrawingId` moves from `achart-view` to
`achart-core`, and the view re-exports it.

The host drives tools. A `Tool` has `create`, `drag` and `draw`, each taking the drawing's state
and a `Frame`, the plot's time scale and linear or log y scale. A drawing is placed in time and
value, so it stays on its bars when the view moves, and a drag moves its points by the
pointer's move in pixels, so a drawing on a log scale keeps its shape on screen. `draw` returns
commands and shapes tagged with the `Part` they stand for, the body or a numbered handle, and the
host tags them with the drawing's id for `hit_test`.

The `Editor` in the new crate `achart-tools` runs the gestures. A primary press grabs the
handle or body under it and selects the drawing, or with a tool armed starts a new drawing, which
is placed by a drag or by two clicks. Delete removes the selected drawing and Escape cancels.
While a gesture lasts the editor keeps a draft and draws it, and leaves the graph alone; when the
gesture ends it makes one edit, or none if nothing changed. So each gesture is one undo step and
one journal entry, with no group to open and close, and a click that only selects makes no edit.
Every drag starts from the state and pointer position at the press, so rounding through pixels
doesn't add up over a long drag.

The trendline is native, in `achart-tools`, which may depend on `achart-core`, `achart-draw` and
`achart-view`. It is in `crates/` because a trendline assumes nothing about markets (ADR 0030).
Its state is a MessagePack array of the start's time in nanoseconds and value, then the end's.
A reader ignores items after the fourth, so a later version can add a colour or a line style at
the end and older readers still draw the line.

When `tool` plugins come, each of the three calls becomes an ABI message, with the frame's scales
and the drawn commands and shapes encoded as they are, and the editor calls a plugin as it calls
a native tool.

## Consequences

- One undo walks back through drawing and node edits in the order they were made, and a replay
  rebuilds the drawings of the session it repeats.
- The journal has three more host edits, a breaking change to `HostEdit`.
- `Graph::save` puts the drawings in `SavedGraph::drawings` in drawing order, and
  `achart-workspace` writes them as the `drawings` of ADR 0035. `Graph::load` adds them back
  after the nodes, numbered from 0 in that order, and, like the nodes, outside the undo history
  but in the journal's first step, so a replay rebuilds them. Node ids are kept on load because
  they seed each node's random numbers and the app names nodes by them. A drawing id seeds
  nothing, and nothing saved refers to one (the editor's selection lasts only as long as the
  session), so a load can number the drawings from 0 without reserving ids as
  `HostEdit::Reserve` does for nodes.
- A drawing whose tool the app doesn't have, such as one from a plugin that isn't installed,
  stays in the graph and is saved, but isn't drawn or hit. The graph keeps every drawing without
  reading it, so a load needs nothing like `keep_unbuilt` for drawings.
- Drawings are keyed by time, as the viewport is. A session-time frame and charts keyed by
  something else come when the view supports them.
- A tool can't use a gesture the editor doesn't run, such as a path placed by many clicks,
  until the editor learns it.
- Snapping to bar values (DESIGN §9) fits in the editor or a tool's `drag` later.
- The `tool` role's ABI messages and SDK export came with #198, in
  [ADR 0048](0048-tool-plugins.md).

## Amendment: the trendline's colour (#212)

The trendline draws with the drawing tokens of ADR 0039 in place of a fixed orange, so a theme
change restyles it, and `Trendline` has no fields. A user can give one line a colour of its own:
`TrendlineState::color`, a `Color` that the line is drawn in instead of `color.drawing` while it
isn't selected.

The colour is a fifth item in the state's array, the unsigned integer `0xRRGGBBAA`, written only
when the line has one. A line without a colour saves the same four items as before, so states
saved before #212 read as lines without a colour, and a reader from before #212 ignores the fifth
item and draws a coloured line in the theme's colour. A later version that adds a sixth item
writes nil as the fifth for a line without a colour, and this reader reads nil as no colour.
An older version still drops the fields it doesn't know when it moves a line, as the version
before #212 drops the colour. Keeping unknown fields through an edit would need the state to
carry bytes it can't read, which no tool needs yet.

A colour per drawing is the tool's business, not the graph's: the graph still keeps the state
without reading it, and each tool decides whether its drawings have colours.
