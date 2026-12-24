# 0053: What the desktop host may depend on

- Status: accepted, amended by [ADR 0055](0055-desktop-workspaces-and-node-links.md), [ADR 0068](0068-lite-web-build.md) (the plain chart moves to `achart-chart`) and #1040 (steps after the clock is set back)
- Date: 2026-12-10
- Issue: #230
- Settles: what [ADR 0023](0023-open-app-and-desktop-host.md) left open

## Context

ADR 0023 puts a native host crate, `achart-desktop`, in the engine: the window and event loop,
the wasmtime runtime, real I/O behind `achart-host`'s backends, and later workspaces, plugin
installs and the trust screens. It left open which crates `achart-desktop` may depend on, to be
decided in `scripts/check-layering.sh` when the crate was made.

The crate sits at the top of the engine's layers (DESIGN §4). Everything below it was layered
so that no engine crate pulls in a window, a GPU or a WASM runtime, and `achart-frontend-wgpu`
depends on `achart-draw` and `achart-text` so that it can't reach into the engine. The host has to join
those halves: it steps the graph, runs plugins on wasmtime, and hands the frontend draw lists
built from the graph's outputs. Workspaces (#56), plugin installs and grants (#59), layouts
(#60), settings (#61) and several windows (#131) will be built on it.

## Options

1. **Engine crates only, with the window left to the app.** The host would hold the graph,
   the plugins and the I/O, and each app would write its own winit loop and draw with the
   frontend. Every desktop app on the engine would then write the same event loop again,
   which is the code ADR 0023's rule moves into the engine.
2. **Everything in the workspace.** The simplest to write, but then the host could link the
   market crates in `plugins/`, which ADR 0030 keeps out of engine crates, or the test plugins.
3. **The engine's runtime crates and the frontend, but no market crates or plugins.** The host
   may use `achart-core`, `achart-abi`, `achart-draw`, `achart-view`, `achart-series`,
   `achart-host`, `achart-host-wasmtime`, `achart-text` and `achart-frontend-wgpu`. Its dependency tree may hold
   wgpu, winit and wasmtime, which check-layering keeps out of engine crates, but not wasmi,
   Extism, PyO3 or tokio.

## Decision

Option 3. Each dependency has a reason:

- `achart-core` for the graph it steps, and `achart-abi` for the `HostError` a storage backend
  answers with, which `achart-host` doesn't re-export.
- `achart-host` and `achart-host-wasmtime` to run plugins as nodes, with the bus and the
  backends.
- `achart-frontend-wgpu` and `achart-draw` to draw, and `achart-view` and `achart-series` for
  the plain chart whose input the host handles: the viewport, crosshair and line series.
- `achart-text` to prepare a registry from the app's fonts and the names in its themes
  ([ADR 0061](0061-theme-roles-surfaces-fonts-dashes.md), #87). The host knows when those
  themes change and can read installed faces before layout. Sharing the registry keeps every
  window and the host's text measurements on the same faces.
- winit for the window, at the frontend's version, because the frontend's input translator
  reads winit's events and a window from another version would give it events of the wrong
  type. The host turns on the window handles that `WindowRenderer::new` needs, and Wayland's
  title bars. The frontend keeps its own features, so its public API doesn't grow a re-export
  of winit.

`achart-tools` and `achart-workspace` aren't on the list. They come in when the host runs the
drawing editor and saves workspaces (#56), each with a line added here.

[ADR 0068](0068-lite-web-build.md) moves the plain chart into `achart-chart`, so the web host
shares it, and the host and the demo depend on that crate. The host no longer needs
`achart-series`; its tests still build the chart's errors with it.

The demo, `achart-demo`, may depend on `achart-desktop`, `achart-core`, `achart-draw` and
`achart-host`, with the same forbidden list. It loads its plugins as `.wasm` files, so it
doesn't depend on them.

The host gives the graph its time from the wall clock, and never lets a step's time go back.
(Amended by #1040.) If the clock is set back, the steps go on from the last time at the pace of a
monotonic clock until the wall clock is ahead again. The waits that plugins and the host measure
in steps, such as a reconnect or an autosave, then end when they should. Steps a nanosecond apart
would keep the time closer to the clock, but every such wait would last until it caught up. The
price is that the steps stay ahead by as much as the clock went back, for as long as the app runs
or until the clock is set forward. A clock set forward ends each wait at once, as the time a
computer sleeps does.
The journal records each step's time, so a replay reads no clock (DESIGN §7).

## Consequences

- `achart-desktop` and `achart-demo` are native only, like the frontend, and stay out of the
  `wasm32` checks (D1).
- A desktop app on the engine depends on `achart-desktop` and gets the event loop, plugins on
  wasmtime and a file store for each plugin without writing them.
- The host's public API takes winit types, `PhysicalSize` for a window's size, so a winit
  upgrade is a breaking change of the host, and the host and the frontend upgrade together.
- The HTTP, WebSocket, server-sent event and keychain backends will each need a network or
  keychain crate. Each is a dependency to decide in its own issue (#231, #232, #233, #234).
