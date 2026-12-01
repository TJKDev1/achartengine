# 0013: The view lives in `achart-view`, beside the core

- Status: accepted
- Date: 2026-12-01
- Issue: #134

## Context

DESIGN §4.1 put scales, axes, the viewport, layout, draw-list generation and hit-testing in
`achart-core`, next to the column store and the dataflow graph. Of those, only the scales
existed: about 1,400 of core's 5,600 lines outside its test files, used by `achart-series` alone.

The M4 queue adds the rest: the viewport (#112), hit-testing (#113), the crosshair (#114), panes
and y-axes (#116), level of detail (#118), the session-time scale (#121), formatting (#126) and
time ticks in a time zone (#78). Every crate that depends on core would carry that code,
including `achart-abi`, `achart-host`, `achart-sdk` and so every compute plugin. A change to a
scale would also change the crate those plugins build on.

## Options

1. **Keep one core crate** for the data model, the graph and the view. No new crate, but compute
   plugins link view code they never call.
2. **A view crate, `achart-view`,** on top of `achart-core` (and `achart-draw` when it draws).
   It takes the scales now, and the viewport, layout, hit-testing, ticks and formatting as they
   are built. Core keeps the columns, datasets, schemas, changes, the graph, the journal,
   `Recompute`, the random generator (`Rng`) and the calendar, which columns use.
3. **Option 2 with the scales in `achart-series`.** One crate fewer, but the viewport and
   hit-testing need the scales too, so they would have to live in `achart-series` or depend on
   it, and every series plugin would link them.

## Decision

Option 2. It costs least now, before #112 and #121 add more view code to move. `achart-view` is
`no_std` + `alloc` under ADR 0002's rules, so D1's `wasm32` guarantee holds for it too.

The time scale needs the calendar arithmetic, which `Timestamp::from_date` also uses, so core
makes its `calendar` module public instead of the view keeping a second copy. That module, with
its `Date` struct and two conversion functions, is now public API that core commits to. `libm`,
which only the scales used, moves with them.

## Consequences

- `achart-core` has no dependencies left, and its public API loses the scales. `achart-series`
  and the frontend's examples import them from `achart-view`.
- `scripts/check-layering.sh` lets `achart-view` depend on `achart-core` and `achart-draw`, and
  core on nothing. `achart-abi`, `achart-host` and `achart-sdk` may not depend on the view.
- Issues that say "Core:" for view work (#78, #112, #113, #114, #116, #118, #121, #126) now
  belong to `achart-view`. Level of detail stays a view concern: it picks rows for the pixels on
  screen, which only the view knows.
