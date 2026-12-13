# 0051: Several charts in a window, linked by group

- Status: accepted, amended by [ADR 0062](0062-layered-settings-presets-and-sharing.md) (a chart's symbol, timeframe and window are graph state, saved in format version 6), [ADR 0065](0065-series-plugins.md) (chart-layout and link-group edits join the history as app edits), [ADR 0066](0066-windows-in-workspace-json.md) (a chart may show every row, and a window's layout saves in format version 5) and #357 (a layout names the graph's charts by their ids, and a chart's symbol is the graph's)
- Date: 2026-12-10
- Issue: #60
- Amends: [ADR 0035](0035-workspace-json.md)

## Context

#60 asks for several charts in one window, split and resized, whose crosshair and symbol can be
linked, with the layout saved in the workspace. ADR 0023 split it into a mechanism in the engine
and a UI in the app: the engine holds what every app on it would otherwise write again, which
here is the layout model, the pixel maths and hit-testing, the linking rules and the save
format. Menus, drag feedback and how a link group looks stay in the app, and drawing goes to
`achart-desktop` (#230).

A chart today is a `Viewport` and a `PaneLayout` (ADR 0018), both app state outside the journal
(DESIGN §4.1), and `workspace.json` holds one of each (ADR 0035). ADR 0018 turned down a layout
tree for panes because a chart's panes only stack, and left several charts side by side to #60.
Charts placed by the user split in both directions: two side by side, the right one split into
two above each other.

Linked charts can show different timeframes. When the cursor is over an hourly chart at 14:00,
a daily chart in its group should mark the day that holds 14:00. `Crosshair::at_time` picks the
nearest row, which after noon is the next day's bar, a value from the future.

The bus (§6.4) will carry crosshair sync between plugins and windows (#117), and is being built
alongside this work, so the linking logic can't depend on its messages.

## Options

For the layout:

1. **A grid** of rows and columns with spans. Charts nested in both directions, as above, need
   spans that change when a neighbour splits, and dragging one line between cells moves every
   chart in that column.
2. **A split tree:** a split lays out two or more children left to right or top to bottom, each
   with a share of its area, and a leaf is a chart. Dragging the divider between two children
   changes only those two, which is what docking UIs and code editors do.
3. **Free-floating charts** with their own rectangles. Nothing keeps them from overlapping or
   leaving gaps, so the app would rebuild a tiling on top.

For where it lives:

1. **`achart-view`,** beside the viewport and the panes it holds. It already does the pane maths
   and hit-testing in pixels, has no I/O, and builds for `wasm32`.
2. **A new crate** above the view. It would hold one module and need a layering decision for no
   gain.
3. **`achart-desktop`.** A second host, such as one in a browser, would write it again, which
   ADR 0023's rule puts in the engine.

For linking:

1. **Link groups as ids on each chart,** with the following done by pure functions the app calls
   whatever carried the event: the layout lists a chart's linked charts and sets a symbol across
   its group, and the crosshair has a constructor for a linked chart.
2. **Bus messages,** with each chart subscribing to its group's topic. That ties the logic to the
   transport, and charts in one window would talk through the bus for what one function call
   does.

For the save format:

1. **Version 4,** with one `layout` tree in place of version 3's `viewport` and `panes`. A
   version 3 file opens as a layout of its one chart.
2. **Add `layout` to version 3** and keep `viewport` and `panes` beside it. An engine that reads
   version 3 but not `layout` would open the file with one chart and drop the others when it
   saves, which ADR 0035's rule forbids, and the file would say the first chart's state twice.

## Decision

A split tree in `achart-view`, link groups as ids with pure functions, and format version 4.

**Layout.** `ChartLayout` holds a tree of `LayoutNode`s: a chart with its `ChartId`, or a
`Split` with a `SplitId`, a `Direction` (left to right or top to bottom) and at least two
children, each with a share, a finite number above zero. Shares work as pane heights do: a
child gets its share of the split's pixels, so charts keep their proportions when the window
resizes, and a dragged divider changes the two children beside it and keeps their total.

A leaf holds the chart's state, `Chart`: its viewport, its panes, its link group and its symbol.
Keeping the state in the tree means a split or a remove can't leave a chart without a place or a
place without a chart. `ChartLayout::new` checks a saved tree, and the edits keep it valid:
`split` puts a new chart beside one, joining its split if that has the same direction and
otherwise making a new split of the two; `remove` gives the chart's share to its neighbour
before it, or after it if it was first, and a split left with one child gives way to that child;
`move_divider` drags a divider and keeps each child at a minimum size in pixels. Ids are handed
out from one counter and not again while the layout lives, as pane ids are.

The edits don't return inverses as pane edits do. Splitting a chart and removing the new one
doesn't always give back the old shares, since the removed share goes to a fixed neighbour, so
an exact inverse would need an edit for each case. A layout holds a handful of charts, so the
app keeps a clone from before an edit to take it back. That stays open for when layout joins
the undo history, as it does for panes (ADR 0018).

**Geometry.** An `Area` is a rectangle as two `Span`s of pixels, x and y, so a chart's area goes
straight to `Viewport::x_scale` and `PaneLayout::pane_spans`. `areas` gives each chart's area,
with neighbours sharing their edge and the last child ending exactly at its split's edge, as
`pane_spans` does. `chart_at` finds the chart under a point, an edge going to the first chart.
`dividers` gives each divider's line, and `divider_at` the nearest within a tolerance, the outer
split winning a tie where two dividers meet.

**Linking.** A `LinkGroup` is a number on each chart, and charts with the same number follow
each other. Groups are workspace-wide, so charts in two windows (#131) can share one.
`ChartLayout::linked` gives the other charts in a chart's group, and `set_symbol` sets a symbol
on a chart and its group and returns each chart that changed with its old symbol, for the app
to rebuild their sources and to take the change back. The symbol is a string the engine doesn't
read; principle 3 keeps markets out of the engine, and a sensor's name works as well as a
ticker.

`Crosshair::linked` builds the crosshair a chart shows for a time from another chart: the row is
the last visible one at or before the time, the as-of rule `values_as_of` already uses, so the
daily chart above stays on the day of 14:00. Outside the chart's visible range it gives `None`,
and the chart draws no crosshair.

**On the bus.** The crosshair topic of #117, `crosshair.1`
([ADR 0052](0052-commands-and-shared-topics.md)), carries the link group and the crosshair's time,
`None` when the cursor leaves the chart. A window that gets one calls `charts_in` for the group and
`Crosshair::linked` for each of its charts in it, with the chart's own x scale and key. A symbol
change on `symbol.1` carries the group and the symbol, and the window calls `set_symbol` on one of
its charts in the group. A window skips the messages it published itself. Within one window the app
calls the same functions directly, without the bus.

**Format.** Version 4 replaces `viewport` and `panes` with `layout`: `null` without a chart, or
a node. A chart node has `chart` (its id), `viewport`, `panes`, `link` and `symbol`, the last two
`null` when unset. A split node has `split` (its id), `direction` (`"left-to-right"` or
`"top-to-bottom"`) and `children`, each `{"share": ..., "node": ...}`. Versions 1 to 3 open as a
layout of their one chart with id 0, its panes or the default ones if `panes` is `null`, and no
group or symbol; with a `null` viewport they open with no layout. A frozen version 4 file joins
the fixtures.

## Consequences

- `Workspace` has a `layout` field in place of `viewport` and `panes`, which breaks code that
  builds one, and `ReadError` has a `Layout` variant.
- Each level of splits nests JSON three levels deeper, and the parser allows 64 (ADR 0035), so a
  layout 19 splits deep would save but not open again. `ChartLayout` keeps every chart inside at
  most 16 splits (`MAX_DEPTH`): `split` refuses to go deeper and `new` refuses a deeper tree.
- The app still builds the UI: commands to split and close charts, divider dragging with
  `divider_at` and `move_divider`, a link-group picker, and turning a symbol into sources.
  `achart-desktop` draws the charts in their areas and the dividers on their lines (#230).
- Moving a chart to another place in the tree, and windows of their own (#131), are left for
  when the app needs them. #131 will save a layout per window, in a later format version.
