# 0066: Windows in workspace.json, and one viewport for the view and the save

- Status: accepted, amended by [ADR 0060](0060-theme-layers-and-knobs.md) (a window and a chart may have an optional `theme` member in version 5)
- Date: 2026-12-12
- Issue: #243
- Amends: [ADR 0035](0035-workspace-json.md), [ADR 0051](0051-chart-layouts-and-link-groups.md),
  [ADR 0055](0055-desktop-workspaces-and-node-links.md),
  [ADR 0058](0058-several-windows-on-one-host.md),
  [ADR 0065](0065-series-plugins.md) (a chart-layout app edit carries no viewports, and
  `workspace.json` version 6 is the bump of #296, not of #243)

## Context

[ADR 0058](0058-several-windows-on-one-host.md) lets an app on `achart-desktop` open several
windows on one host, each with a `ChartLayout` ([ADR 0051](0051-chart-layouts-and-link-groups.md)),
and left saving them to #243. `workspace.json` version 4 holds one `layout`
([ADR 0035](0035-workspace-json.md)), and achart-app needs the windows saved to open and save
workspaces (TJKDev1/achart-app#20).

A chart's range lived in two places. `ChartView` kept its own viewport, `None` until the user
panned or zoomed, and drew every row while it was `None`, with each new row coming into view.
The layout's `Chart` had a `Viewport` that nothing drew, so the demo passed a placeholder range,
and a window opened from a saved layout would have ignored the saved one. A `Viewport` is always a
range, so the layout couldn't say "every row" at all. Writing the view's range into the layout
before a save doesn't fix that: after Home the view is back to `None`, and the layout would keep
the stale range.

achart-app autosaves only when the workspace changed (#278). `Graph::revision` tells it about
the graph; the windows need an answer too.

The panel and shell roles ([ADR 0063](0063-panel-role-and-achart-ui.md),
[ADR 0064](0064-shell-role.md)) put state in `workspace.json` too (#309): each window's panels
and each shell's state. [ADR 0062](0062-layered-settings-presets-and-sharing.md) makes windows,
charts and each node's owner graph state, saved in version 6, and keeps a window that holds
panels open when its last chart moves out.

## Options

Where a chart's range lives:

1. **In the layout only.** `Chart::viewport` becomes `Option<Viewport>`, `None` for every row,
   and `ChartView` draws and edits the viewport of the `Chart` it is given. The saved layout is
   what the window draws.
2. **In the view, copied into the layout before a save.** Two copies to keep in step, and the
   app has to remember the copy before every save.
3. **A follow flag beside a `Viewport` in the layout.** The flag and the range can disagree,
   and a chart that follows has a range nothing reads.

How a window is named in the file:

1. **By the key it has,** written as `window`, and opened with the same key, as a load gives
   each node its saved id (ADR 0035). The app can tie state of its own to the key.
2. **By its place in the list,** with new keys on open. Nothing outside the file could refer to
   a window.

How the app tells whether the windows changed since a save:

1. **Compare** what `Windows::saved` gives now with what it gave at the save.
2. **A revision** that every layout edit bumps. Every edit of a layout, a viewport or a symbol,
   in `Windows` and in `ChartView`, would have to bump it, and a missed one would skip a save.

## Decision

Option 1 in each case.

**The range.** `Chart::viewport` is `Option<Viewport>`: `None` shows every row, from the first of
what the chart plots to the last, so rows that come in later come into view. `ChartView` keeps
no viewport. `draw`, `draw_in`, `input`, `input_in` and `crosshair_time` take the layout's
`Chart`; a pan or a zoom sets its viewport and Home sets it back to `None`. `Windows` passes each
chart of a window's layout to its view, so the layout `Windows::saved` gives is the one the
windows draw. A new chart has a `None` viewport, and the demo's placeholder range goes. The view
still plots every line in one pane and doesn't read the chart's panes, which #292 changes; the
panes save as the app set them.

**Viewports stay out of the history.** [ADR 0065](0065-series-plugins.md) records a chart-layout
edit as an app edit, from clones of the `ChartLayout` before and after it, and the viewport now
lives in that layout. A chart-layout app edit carries no viewports: the bytes the app records
leave them out, and applying the edit, or taking it back, keeps the current viewport of each
chart that stays. A chart that comes back through an undo has no viewport, so it shows the
newest rows. Undoing a split leaves the other charts where the user moved them, and the viewport
stays view state outside the history, as ADR 0065 and DESIGN §4.1 keep it. App edits land with
#317.

**The format.** Version 5 replaces version 4's `layout` with `windows`, a list of
`{"window": key, "layout": ..., "panels": [...]}`, each layout as version 4 writes it except that
a chart's `viewport` may be `null`. The writer puts the windows in the order of their keys, and
readers take them in any order. A version 4 file opens as one window with key 0, or none if its
`layout` is `null`, and versions 1 to 3 open the same way with their one chart. Version 4 keeps
refusing a `null` viewport, since it never wrote one. A window and a chart in its layout may also
have an optional `theme` member, their theme layer, which an engine from before it reads past
(ADR 0060).

`check_windows` holds the rules the windows keep, and reading checks them
(`ReadError::Windows`):

- Each key is below 2^53 (`MAX_WINDOW_KEY`) and names one window. JSON readers in other
  languages keep integers up to 2^53 exactly, so a key above it could come back as another key.
- A window has a chart, a panel, or both. One with panels alone has a `null` layout, as ADR 0062
  keeps such a window open.
- No node is a panel twice, in one window or in two.

`Host::save_workspace` runs the same check before it writes anything and refuses with
`WorkspaceError::Windows`, so the host never writes a file the reader refuses.

**Panels and shells.** Version 5 also reserves what #309 fills, as ADR 0064 sets out: a window's
`panels`, the node ids of its panels, and a top-level `shells`, an object of each shell's state in
hex by the shell's id. Both are optional when read and written empty today. The engine keeps
what it reads: a window `Windows::restore` opens keeps its panels for `Windows::saved`, and the
host writes the shells' states the latest open read into each save, so a workspace from a later
engine doesn't lose them.

`panels` stands in until owners are saved (#326). Version 6 saves each node's owner in the graph
and drops `panels`, and reading a version 5 file turns each window's `panels` into owners. The
other changes ADR 0062 and [ADR 0065](0065-series-plugins.md) list (windows and charts in the
graph, settings layers, series and app edits) all go into that one version 6, which treats
version 5's ids this way:

- A version 5 window key becomes the graph's id for that window.
- Version 5 chart ids are per window, so two windows can each have chart 0. Version 6 gives
  each chart a fresh id, unique across windows, as #325 hands them out.

**`Windows`.** `saved` gives each window's key, layout and panels; `Host::save_workspace` takes
them and `Host::open_workspace` returns them in `Opened::windows`. `restore` checks them as the
reader does (`WindowError::Saved`), closes every window and opens the saved ones with their
keys, asking the app for a `ChartView` for each chart. Windows opened after get keys above every
saved one. `open` counts up from there and can't reach 2^53 in practice: a window a second takes
285 million years. Only a hand-edited file with a key just below the bound leaves few keys, and
the save refuses a key at the bound.

A window that holds panels stays open when `move_chart` takes its last chart out, with no layout,
and a chart moved into it becomes its only chart. A window left with neither closes.

**Telling a change.** The app compares `Windows::saved` with what it gave at the save. A chart is
a viewport, a few panes and a symbol, so a handful of windows is a few kilobytes to copy and
compare, and that doesn't grow with the graph or its rows. What `saved` gives changes with a
pan, a zoom, Home, a layout edit, or a symbol change, from the user or from a linked chart or
plugin. It never changes with the pointer, the crosshair or new rows: a chart showing every row
keeps its `None` viewport while rows come in, and a press with no move doesn't pan.

**Sizes and positions** of the windows aren't saved: the event loop owns them and `Windows`
doesn't see them. #334 adds them.

## Consequences

- `Chart::viewport` is an `Option`, `Workspace` has `windows` and `shells` in place of `layout`,
  `Host::save_workspace` takes `&[SavedWindow]` and `Opened` has `windows`. `ChartView` loses
  `viewport` and `set_viewport`, and its drawing and input methods take a `Chart`.
  `ChartWindow::layout` and `ChartWindow::focus` return an `Option`.
- `Windows::open` draws the `Chart`'s viewport, so an app that passed a placeholder range now
  sees that range. It passes `None` to show every row.
- The layout nests two levels deeper in version 5, inside `windows` and the window's object. A
  chart inside `ChartLayout::MAX_DEPTH` splits nests 58 levels deep, within the parser's 64, so
  every layout the engine builds still opens.
- The demo saves its windows on Ctrl+S and opens them on start. A range the user moved to comes
  back as saved, and since the walk dates bars by the clock, it shows the earlier run's time
  until Home.
- Until #334, reopening a workspace opens each window at the size the system picks.
