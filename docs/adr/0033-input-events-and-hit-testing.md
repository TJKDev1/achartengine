# 0033: Input events live beside the draw commands, and hit-testing searches shapes

- Status: accepted, amended by [ADR 0065](0065-series-plugins.md) (a series' shapes name rows of its main input)
- Date: 2026-12-09
- Issue: #113

## Context

The wgpu frontend draws but sends nothing back (DESIGN §4.5), and the view has no way to say what
is under the pointer (§4.1). Charts need pointer, wheel, key and touch events to pan, zoom and
move the crosshair, and the trendline tool (T6, #17) needs to know when the pointer is on one of
its handles. Three things aren't settled: where the event types live, how the frontend gets them
from the platform, and what the hit-test searches. Tool plugins will receive events through the
ABI, but no plugin has the `tool` role yet.

The frontend may depend on `achart-draw` alone (`scripts/check-layering.sh`), and plugins and a
browser frontend need the same events, so the types have to sit in a `no_std` crate that all of
them already link.

## Options

For the event types:

1. **A module in `achart-draw`.** Every frontend and every plugin that draws already links it, it
   is `no_std`, and events use its `Point`, in the pixels draw commands use. The crate becomes
   "what crosses between a frontend and the engine" in both directions, which its name doesn't
   say.
2. **A new crate, `achart-input`.** A clearer name, but a crate that every frontend and drawing
   plugin needs next to `achart-draw` anyway, and a new entry in the layering.

For the hit-test:

1. **Search a list of shapes the caller builds**, each tagged with what it stands for (a series
   row, a drawing or a handle). Series and drawings already turn their data into pixels to draw
   it, so they can emit shapes beside their commands, and the view needs no knowledge of how a
   candle or a trendline looks.
2. **Ask each series and drawing** through a trait. More flexible, but a trait with one caller,
   and plugins couldn't answer it without a round trip per pointer move.

## Decision

Input events are the `input` module of `achart-draw`: `Input` is a pointer, wheel, key or touch
event, in the pixels of draw commands, with the modifier keys held. Text typing stays with the
input-method events of ADR 0009. `achart-frontend-wgpu` turns winit's window events into them
with an `InputTranslator`, which keeps the last cursor position and modifiers because winit reports
those separately. That makes winit a normal dependency of the frontend, where DESIGN §4's
diagram already puts it; it was a dev-dependency for the examples. The library turns on only
the X11 and Wayland backends winit needs to build on Linux; window handles and title bars are
features the app picks, as the `candles` example does.

`achart_view::hit_test` takes a list of `HitShape`s (a disc, a segment or a rectangle, each with a
`Target`), a point and a tolerance in pixels, and returns the target hit. Handles win over
drawings and drawings over series rows, whatever their distances, because a trendline's line
runs through its handles; among one kind the nearest wins, and on a tie the later shape, which is
drawn on top. The app gives `SeriesId`s, as it does `PaneId`s. The graph gives `DrawingId`s
([ADR 0038](0038-drawings-and-tools.md)); this ADR first had the app give them.

How a `tool` plugin receives events and returns its shapes is left to the ABI work for T6 (#17).
It will encode `Input` and `HitShape` as they are, so this ADR changes no ABI today.

## Consequences

- Frontends and plugins share one event type, and a host hit-tests an event against the shapes
  it drew without converting coordinates.
- Series and drawings that want to be hit emit shapes as well as commands. The search is linear,
  which is enough for what is on screen with level of detail (a few marks per pixel column), and
  can get an index later without changing its signature.
- `achart-draw` holds input as well as output types; if that grows, splitting it out is a rename.
- Events that winit reports with a `DeviceId` can't be built in tests without `unsafe`, so the
  translator's dispatch is tested through its helpers (`.cargo/mutants.toml`).
