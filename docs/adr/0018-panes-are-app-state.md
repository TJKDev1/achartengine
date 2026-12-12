# 0018: Panes and y-axes are app state with ids

- Status: accepted, amended by [ADR 0065](0065-series-plugins.md) (series carry their placements, and pane edits join the history as app edits)
- Date: 2026-12-01
- Issue: #116

## Context

A chart had one plot area: a `Viewport` with one y range, and series drawn with one x scale and
one y scale. An indicator like RSI belongs in its own plot under the price, on a scale of its
own, and volume often shares the price's plot on a hidden scale. The plots share the x-axis, so
one viewport still says which keys all of them show.

The layout has to be saved with the workspace, edited by the user (added, removed, moved,
resized), and the series need to say which scale places them. DESIGN §4.1 makes the viewport
plain state the app owns, outside the journal, and says layout will join the undo history as
host edits with inverses when it exists. The history lives on the graph in `achart-core`, which
can't depend on `achart-view`, and nothing decides yet how view state would enter it.

## Options

1. **A layout tree** of rows and columns, as a docking UI has. It covers more than a chart
   needs: the panes of a chart only stack, and #60 covers several charts side by side.
2. **A stack of panes in `achart-view`, as plain data with ids.** Each pane has a height and
   y-axes, and series name their axis by id. A height is a share of the chart's pixels, so a
   resized window keeps the proportions. The app owns the state, like the viewport.
3. **Option 2, with edits recorded by the graph's history.** Undo would cover layout too, but
   core would need a way to hold view edits it can't name, which is a decision about the history
   this change doesn't need to make.

## Decision

Option 2. `PaneLayout` holds the panes from top to bottom, and each `Pane` has an id, a height
and at least one `YAxis`. An axis has an id unique across the chart, a side for its labels (left,
right or hidden) and a `YRange`, fixed or fitted to the series on it. A series keeps its axis's
id; the layout gives that axis's pixels, and the axis's range gives the values, so the app builds
the y scale the series draws with, linear or log. Ids stay the same when other panes move or go,
and ids of removed panes and axes aren't handed out again, so a stale id finds nothing.

The engine has no serialization library, and the workspace format isn't written yet (#128). The
layout's types are plain data with public fields, so the app writes out `PaneLayout::panes` in
whatever form its workspace uses and rebuilds the layout with `PaneLayout::new`, which checks
what the edits keep true.

An edit returns what it replaced or removed (the pane and its index, the old height, the old
axis), so the app or a later history can take it back; a dragged divider is set back with the two
old heights. Whether layout edits go through the graph's history stays open.

## Consequences

- The viewport's own `y` range serves a chart with one plot. With panes, each axis has its own,
  and the viewport gives only the keys.
- Series stay plain functions that take a y scale; the app keeps which series is on which axis.
  When series become graph nodes or plugins, that mapping may move with them.
- A layout rebuilt from saved panes may hand out the id of a pane removed before it was saved.
  The app saves which axis each series is on in the same file, so nothing refers to such an id.
- When layout joins the history, the inverses are already here: an insert at the removed index,
  a move back, and the old height or axis.
