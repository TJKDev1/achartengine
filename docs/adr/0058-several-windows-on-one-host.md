# 0058: Several windows on one host

- Status: accepted, amended by [ADR 0062](0062-layered-settings-presets-and-sharing.md) (windows are graph state, saved in format version 6, and a window with panels stays open when its last chart moves out), [ADR 0064](0064-shell-role.md) (a window holds panels, and a shell arranges it), [ADR 0066](0066-windows-in-workspace-json.md) (the windows save in `workspace.json` version 5) and #357 (a window's key is the graph's window id, and a moved chart keeps its id)
- Date: 2026-12-10
- Issue: #131

## Context

#131 asks for windows the user opens and closes, with charts that move between them, one graph
and one host behind them all, and a viewport and input focus for each window. DESIGN §4.5 gives
window management to the frontend, and §4.7 has `achart-desktop` run one window from winit's
event loop with an `App` that gets input and draws for it. [ADR 0051](0051-chart-layouts-and-link-groups.md)
gave each window a `ChartLayout` and made link groups workspace-wide so that charts in two
windows can follow each other, and [ADR 0052](0052-commands-and-shared-topics.md) carries the
crosshair and the symbol between windows on `crosshair.1` and `symbol.1`.

The renderer opened its own wgpu instance, adapter and device for each `WindowRenderer`. A
second window would have opened a second device with its own memory.

Workspace open and save (#56) is being built at the same time, on `workspace.json` version 4,
which holds one layout. Saving several would take version 5.

## Options

Where the windows' charts live:

1. **A model in `achart-desktop`, `Windows`,** with no winit in it: each window a `ChartLayout`
   and a `ChartView` for each of its charts, which chart has the keyboard, and the links. The
   event loop only opens and closes winit windows to match it, so tests cover the model without
   a display.
2. **In the event loop,** beside each winit window. Nothing of it could be tested without a
   display, and every app would keep the same bookkeeping.

How the event loop learns which windows to show:

1. **The app lists them** (`MultiWindowApp::windows`), and after each window event and each
   step the loop opens the ones it lacks and closes the ones no longer listed, stopping when
   none are left.
2. **Commands the app sends,** such as open and close. The loop and the app could disagree
   about what's open after a refused command, which the list rules out.

What becomes of the `App` of one window:

1. **It stays, run by the same loop** through an adapter that lists one window until the user
   closes it. Apps written for #230 keep working.
2. **It gains a window argument.** Every app on the host breaks for a feature most don't use.

How linked charts in other windows follow:

1. **Through the bus,** as ADR 0051 says: the window under the pointer moves its own linked
   charts directly and publishes on `crosshair.1` as `window:<key>`, which no plugin id can be
   (ADR 0012). Every other window follows what the bus delivers, and so do plugins and panels
   on the topic. The loop delivers the bus after each input, so other windows follow at once
   and not at the next step.
2. **Directly, since one model holds every window.** Plugins would never see the app's
   crosshair, and a crosshair a plugin publishes would need the bus anyway.

The GPU:

1. **One device for every window:** `Gpu` holds the instance, adapter, device and queue of the
   first renderer, and `WindowRenderer::with_gpu` draws a further window with it. Each window
   keeps its own pipeline, for its surface's format, and its own glyph atlas.
2. **A device per window,** as before. Each window holds its own copy of the device's memory,
   and the second window takes as long to open as the first.

Moving the last chart of a window:

1. **The window closes,** since a window needs a chart (`ChartLayoutError::LastChart`), as
   dragging the last tab out of a browser window does.
2. **The move is refused.** The user would have to open the target window's chart elsewhere
   first.

Saving the windows:

1. **Later, in its own issue (#243),** with format version 5 holding a layout per window. #56
   changes the same files now.
2. **Now, with version 5.** Two format bumps at once would collide.

## Decision

Option 1 in each case. A chart that moves gets a new `ChartId` in the target layout, since ids
belong to a layout, and keeps its `ChartView`, link group and symbol. Each window remembers the
chart last clicked in it, and keys go there; the pointer and the wheel go to the chart under
them, and the chart the pointer leaves gets `PointerAction::Left`. When the chart under the
pointer moves to another window, or its window closes, the window publishes an empty crosshair
for its group, so the charts that followed it stop.

The `ChartView` keeps the viewport it draws, `None` until the user moves it, and the layout's
`Chart` gives its link group and symbol. The layout's viewport and panes aren't read until
windows are saved (#243).

## Consequences

- `achart-frontend-wgpu` has `Gpu` and `WindowRenderer::with_gpu`, and `achart-desktop` has
  `Windows`, `MultiWindowApp` and `run_windows`. `ChartView` draws into an `Area` of a window
  with `draw_in` and `input_in`, and follows a linked chart's crosshair with `follow`.
- The loop redraws every window after an input that changed anything, since a linked crosshair
  can move any of them. With a handful of windows that costs less than tracking which.
- Until #243, closing the app loses the windows and their layouts.
